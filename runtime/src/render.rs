//! Executes recorded NVN commands with OpenGL. Reads guest data through `Mem`, so a frame can
//! run live or be replayed from a capture (`--replay`).
use crate::{gl, log};
use std::{collections::{BTreeMap, HashMap, VecDeque}, ffi::c_void, fs::File, io::Write, path::Path, rc::Rc, sync::{atomic::{AtomicU32, Ordering::SeqCst}, mpsc, Mutex, OnceLock}, time::Duration};
/// Hash map for small integer keys, several times faster than the standard hasher.
pub type Map<K, V> = HashMap<K, V, std::hash::BuildHasherDefault<Mix>>;
#[derive(Default, Clone, Copy)] pub struct Mix(u64);
impl std::hash::Hasher for Mix {
    fn finish(&self) -> u64 { self.0.rotate_left(26) }
    fn write(&mut self, b: &[u8]) { for c in b.chunks(8) { let mut v = [0; 8]; v[..c.len()].copy_from_slice(c); self.write_u64(u64::from_le_bytes(v)) } }
    fn write_u64(&mut self, v: u64) { self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(0xf135_7aea_2e62_a9c5) }
    fn write_u32(&mut self, v: u32) { self.write_u64(v as u64) } fn write_usize(&mut self, v: usize) { self.write_u64(v as u64) }
}
pub static ORIGIN: AtomicU32 = AtomicU32::new(0);
pub static DEPTH: AtomicU32 = AtomicU32::new(0);

#[repr(u32)] #[derive(Clone, Copy, PartialEq, Debug)]
pub enum Op { Program, Ubo, Tex, Vbo, Attribs, Streams, Targets, Viewports, Scissors, DepthRange, Blend, BlendColor, Color, Mask, Depth, Polygon, StencilRef, StencilMask, StencilValueMask, ClearColor, ClearDepth, DrawArrays, DrawElements, CopyBufTex, CopyTexTex, PolyOffset, ClearTarget, CopyStride, Ssbo }
impl Op { pub fn has_blob(self) -> bool { matches!(self, Op::Attribs | Op::Streams | Op::Targets | Op::Viewports | Op::Scissors) } }
#[repr(C)] #[derive(Clone, Copy)] pub struct Cmd { pub op: Op, pub n: u32, pub a: [u64; 9] }
/// Any NVN object with readable state, keyed by guest address.
#[repr(C)] #[derive(Clone, Copy, Default, Debug)]
pub struct Obj { pub ptr: u64, pub size: u64, pub pool: u64, pub gen: u64, pub flags: u32, pub w: u32, pub h: u32, pub d: u32, pub levels: u32, pub fmt: u32, pub target: u32, pub n: u32, pub stride: u32, pub block: u32, pub swz: u32, pub samp: [u32; 6], pub pad: u32, pub sh: [[u64; 2]; 3] }
#[derive(Default)] pub struct Tables { pub objs: Map<u64, Obj>, pub texs: Map<u32, (Obj, u32)>, pub samps: Map<u32, Obj> }

pub enum Mem { Live { rec: Option<BTreeMap<u64, Vec<u8>>> }, File(BTreeMap<u64, Vec<u8>>) }
impl Mem {
    pub fn get(&mut self, a: u64, n: usize) -> &[u8] {
        match self {
            Mem::Live { rec } => { if a == 0 || n == 0 || !crate::kernel::mapped(a, n as u64) { return &[] } let s = unsafe { std::slice::from_raw_parts(a as *const u8, n) };
                if let Some(r) = rec { let e = r.entry(a).or_default(); if e.len() < n { *e = s.to_vec() } } s }
            Mem::File(m) => { let Some((b, v)) = m.range(..=a).next_back() else { return &[] }; let o = (a - b) as usize; v.get(o..o + n).unwrap_or(&[]) }
        }
    }
}
impl Mem {
    /// Like `get`, for data needed only once: what is not in memory stays out of it.
    fn once<'a>(&'a mut self, a: u64, n: usize, buf: &'a mut Vec<u8>) -> &'a [u8] {
        if let Mem::Live { rec: None } = self { if a != 0 && n != 0 && crate::kernel::mapped(a, n as u64) && unsafe { crate::lazy::peek(a, n, buf) } { return &buf[..n] } } self.get(a, n)
    }
}
struct Tex { gl: u32, gen: u64, target: bool, hash: u64 }
#[derive(Clone, Default)] struct Prog { gl: u32, tex: Vec<(u32, u32, bool)>, global: Vec<u32>, ubo: Vec<(u32, u32)>, consts: Vec<(u32, u64, usize)>, inputs: u32, lines: bool, code: Vec<(u32, u64)> }
/// What the GL context already has bound, so that equal bindings are not sent again.
#[derive(Default)] struct Bound { prog: u32, ubo: Map<u32, (usize, u32)>, tex: Map<u32, (u32, u32)>, vbo: Map<u32, (usize, u64)>, attr: Option<(u32, Vec<u32>)> }
/// One shader as the game supplies it: header and code, its constants, and where both came from.
#[derive(Clone, PartialEq, Debug)] struct Stage { data: u64, co: u32, code: Vec<u8>, k: Vec<u8> }
enum Todo { Game((u64, u64), [[u64; 2]; 3]), Stored(Vec<Stage>) }
fn digest(v: &[Stage]) -> u64 { v.iter().fold(v.len() as u64, |h, s| [hash(&s.code), hash(&s.k), (s.k.len() as u64) << 32 | s.code.len() as u64].iter().fold(h, |h, x| (h.rotate_left(17) ^ x).wrapping_mul(0x9E37_79B9_7F4A_7C15))) }
/// cache/shaders.bin: programs seen so far, so that they are ready before the scene that needs them. Record: size, then per stage two sizes and the bytes.
fn pack(v: &[Stage]) -> Vec<u8> { let mut o = vec![]; for s in v { for n in [s.code.len(), s.k.len()] { o.extend((n as u32).to_le_bytes()) } o.extend(&s.code); o.extend(&s.k) } let mut r = (o.len() as u32).to_le_bytes().to_vec(); r.extend((hash(&o) as u32).to_le_bytes()); r.extend(o); r }
fn unpack(mut b: &[u8]) -> Vec<Vec<Stage>> {
    fn take<'a>(b: &mut &'a [u8], n: usize) -> Option<&'a [u8]> { let r = b.get(..n)?; *b = &b[n..]; Some(r) } fn num(b: &mut &[u8]) -> Option<usize> { Some(u32::from_le_bytes(take(b, 4)?.try_into().unwrap()) as usize) }
    let mut all = vec![]; let mut next = || { let (n, h) = (num(&mut b)?, num(&mut b)?); let mut r = take(&mut b, n)?; if hash(r) as u32 as usize != h { return None } let mut v = vec![]; while !r.is_empty() { let (c, k) = (num(&mut r)?, num(&mut r)?); v.push(Stage { data: 0, co: 0, code: take(&mut r, c)?.to_vec(), k: take(&mut r, k)?.to_vec() }) } Some(v) };
    while let Some(v) = next() { all.push(v) } all
}
const RING: usize = 48 << 20; const SEG: usize = RING / 3;
pub struct Renderer { win: gl::Window, ring: *mut u8, buf: u32, at: usize, seg: usize, fences: [usize; 3], fbo: u32, tex: Map<(u64, u32, u32, u32), Tex>, views: Map<(u32, u32), u32>, alias: Map<u32, u32>, copy: [u32; 2], samp: Map<[u32; 6], u32>, progs: Map<(u64, u64), Rc<Prog>>, up: Map<(u64, usize), usize>, white: u32, pub mem: Mem, warned: HashMap<String, u32>, pub shot: Option<String>, ubo_align: usize, layers: Map<u32, u32>, bound: Bound, warm: u32, same: Map<u64, Rc<Prog>>, store: Option<std::fs::File>,
    /// Internal resolution: full-screen targets are this many times larger. `zoom` lists them; `cur` is the factor of the bound target.
    scale: f32, zoom: Map<u32, f32>, cur: f32, vp: [[f32; 4]; 16], sc: [[i32; 4]; 16], views_dirty: bool, meter: Meter }

struct Fmt { int: u32, fmt: u32, ty: u32, bytes: u32, block: u32 }
fn format(f: u32) -> Option<Fmt> {
    let u = |int, fmt, ty, bytes| Some(Fmt { int, fmt, ty, bytes, block: 1 }); let c = |int, bytes| Some(Fmt { int, fmt: 0, ty: 0, bytes, block: 4 });
    match f { 1 => u(0x8229, 0x1903, 0x1401, 1), 5 => u(0x822D, 0x1903, 0x140B, 2), 0xa => u(0x822E, 0x1903, 0x1406, 4), 0xd => u(0x822B, 0x8227, 0x1401, 2), 0x25 => u(0x8058, 0x1908, 0x1401, 4), 0x38 => u(0x8C43, 0x1908, 0x1401, 4), 0x29 => u(0x881A, 0x1908, 0x140B, 8), 0x2e => u(0x8814, 0x1908, 0x1406, 16),
        0x39 => u(0x8056, 0x1908, 0x8365, 2), 0x3b => u(0x8057, 0x1908, 0x8366, 2), 0x3c => u(0x8D62, 0x1907, 0x8363, 2), 0x3d => u(0x8059, 0x1908, 0x8368, 4), 0x3f => u(0x8C3A, 0x1907, 0x8C3B, 4),
        0x32 => u(0x81A5, 0x1902, 0x1403, 2), 0x33 => u(0x81A6, 0x1902, 0x1405, 4), 0x34 => u(0x8CAC, 0x1902, 0x1406, 4), 0x35 => u(0x88F0, 0x84F9, 0x84FA, 4), 0x36 => u(0x8CAD, 0x84F9, 0x8DAD, 8),
        0x41 => c(0x83F0, 8), 0x42 => c(0x83F1, 8), 0x43 => c(0x83F2, 16), 0x44 => c(0x83F3, 16), 0x45 => c(0x8C4C, 8), 0x46 => c(0x8C4D, 8), 0x47 => c(0x8C4E, 16), 0x48 => c(0x8C4F, 16), 0x49 => c(0x8DBB, 8), 0x4a => c(0x8DBC, 8), 0x4b => c(0x8DBD, 16), 0x4c => c(0x8DBE, 16), 0x4d => c(0x8E8C, 16), 0x4e => c(0x8E8D, 16), 0x4f => c(0x8E8E, 16), 0x50 => c(0x8E8F, 16), _ => None }
}
/// Bytes per block and block edge.
pub fn layout(f: u32) -> (u64, u64) { format(f).map_or((16, 1), |f| (f.bytes as u64, f.block as u64)) }
/// Tegra X1 block-linear layout: 64x8-byte GOBs stacked `1 << bh` high.
pub fn deswizzle(src: &[u8], w: usize, h: usize, bpp: usize, bh: u32) -> Vec<u8> {
    let (pitch, bh) = (w * bpp, 1usize << bh); let gobs = pitch.div_ceil(64); let mut out = vec![0; pitch * h];
    let cols: Vec<usize> = (0..pitch).step_by(16).map(|x| (x / 64) * 512 * bh + ((x & 32) << 3 | (x & 16) << 1)).collect();
    for (y, line) in out.chunks_mut(pitch.max(1)).enumerate() { let row = (y / (8 * bh)) * gobs * 512 * bh + (y % (8 * bh) / 8) * 512 + ((y & 6) << 5 | (y & 1) << 4);
        for (d, c) in line.chunks_mut(16).zip(&cols) { let o = row + c; if let Ok(d) = <&mut [u8; 16]>::try_from(&mut *d) { if let Some(s) = src.get(o..o + 16) { d.copy_from_slice(s) } } else if let Some(s) = src.get(o..o + d.len()) { d.copy_from_slice(s) } } }
    out
}
fn level_size(w: usize, h: usize, bpp: usize, bh: u32) -> usize { (w * bpp).div_ceil(64) * 64 * h.div_ceil(8 << bh) * (8 << bh) }
fn shrink(h: usize, mut bh: u32) -> u32 { while bh > 0 && h <= (8 << (bh - 1)) { bh -= 1 } bh }
fn hash(b: &[u8]) -> u64 { let mut h = 0xcbf29ce484222325u64; for c in b.chunks(8) { let mut v = [0; 8]; v[..c.len()].copy_from_slice(c); h = (h ^ u64::from_le_bytes(v)).wrapping_mul(0x9E3779B97F4A7C15).rotate_left(23) } h }
unsafe extern "system" fn dbg(_: u32, t: u32, _: u32, sev: u32, _: i32, m: *const i8, _: *const c_void) { if sev != 0x826B && t != 0x8250 { log!("gl: {}", std::ffi::CStr::from_ptr(m).to_string_lossy()) } }

#[derive(Default, Clone)] struct State { ssbo: Map<(u32, u32), (u64, usize)>, prog: u64, ubo: Map<u32, (u64, usize)>, tex: Map<u32, u64>, vbo: [(u64, usize); 16], attr: Vec<u32>, stream: Vec<u64>, targets: Vec<u64>, depth: u64, sref: [u32; 2], smask: [u32; 2], svmask: [u32; 2], ds: u64 }

impl Renderer {
    pub unsafe fn new(mem: Mem) -> Result<Renderer, String> {
        let win = gl::Window::open(1280, 720)?; let name = std::ffi::CStr::from_ptr(gl::GetString(0x1F01)).to_string_lossy(); log!("gl: {name}");
        if name.contains("llvmpipe") { log!("gl: this is drawing without the graphics card: slow, without thin lines, and it may crash; install the card's driver") }
        if std::env::var_os("GC_GLDEBUG").is_some() { gl::Enable(0x92E0); gl::Enable(0x8242); gl::DebugMessageCallback(dbg, std::ptr::null()) }
        let (mut buf, mut fbo, mut vao, mut white) = (0, 0, 0, 0); gl::CreateBuffers(1, &mut buf); gl::NamedBufferStorage(buf, RING as isize, std::ptr::null(), 0xC2); let ring = gl::MapNamedBufferRange(buf, 0, RING as isize, 0xC2); if ring.is_null() { return Err("no persistent buffer".into()) }
        gl::CreateFramebuffers(1, &mut fbo); gl::CreateVertexArrays(1, &mut vao); gl::BindVertexArray(vao); gl::BindBuffer(0x8893, buf); gl::PixelStorei(0x0CF5, 1); gl::PixelStorei(0x0D05, 1);
        gl::CreateTextures(0x0DE1, 1, &mut white); gl::TextureStorage2D(white, 1, 0x8058, 1, 1); gl::TextureSubImage2D(white, 0, 0, 0, 1, 1, 0x1908, 0x1401, [255u8, 0, 255, 255].as_ptr() as _);
        Ok(Renderer { win, ring, buf, at: 0, seg: 0, fences: [0; 3], fbo, tex: Map::default(), views: Map::default(), alias: Map::default(), copy: [0; 2], samp: Map::default(), progs: Map::default(), up: Map::default(), white, mem, warned: HashMap::new(), shot: None, ubo_align: 256, layers: Map::default(), bound: Bound::default(), warm: 0, same: Map::default(), store: None, scale: std::env::var("GC_SCALE").ok().and_then(|v| v.parse().ok()).filter(|v| (1.0..=4.0).contains(v)).unwrap_or(1.0), zoom: Map::default(), cur: 1.0, vp: [[0.0; 4]; 16], sc: [[0; 4]; 16], views_dirty: false, meter: Meter::new() })
    }
    fn warn(&mut self, s: String) { let n = self.warned.entry(s.clone()).or_default(); *n += 1; if *n == 1 { log!("render: {s}") } }
    /// Copy guest bytes into the ring once per batch; returns the buffer offset.
    unsafe fn upload(&mut self, a: u64, n: usize) -> Option<usize> {
        if let Some(o) = self.up.get(&(a, n)) { return Some(*o) }
        let o = self.at.next_multiple_of(self.ubo_align); if o + n + 0x10000 > (self.seg + 1) * SEG { self.warn("frame buffer full".into()); return None }
        let s = self.mem.get(a, n); if s.is_empty() { self.warn(format!("missing data {a:#x}+{n:#x}")); return None }
        std::ptr::copy_nonoverlapping(s.as_ptr(), self.ring.add(o), n); self.at = o + n; self.up.insert((a, n), o); Some(o)
    }
    /// Room for one more draw. Frames use about 1 MB of their 16; should one ever fill its part, wait for the card and start the part again.
    unsafe fn make_room(&mut self) {
        if self.at < self.seg * SEG + SEG / 2 { return } let f = gl::FenceSync(0x9117, 0); gl::ClientWaitSync(f, 1, 1_000_000_000); gl::DeleteSync(f); self.at = self.seg * SEG; self.up.clear();
    }
    unsafe fn next_segment(&mut self) {
        self.fences[self.seg] = gl::FenceSync(0x9117, 0); self.seg = (self.seg + 1) % 3; self.at = self.seg * SEG; self.up.clear();
        let f = std::mem::take(&mut self.fences[self.seg]); if f != 0 { gl::ClientWaitSync(f, 1, 1_000_000_000); gl::DeleteSync(f) }
    }
    fn zoom(&self, g: u32) -> f32 { if self.scale == 1.0 { 1.0 } else { self.zoom.get(&g).copied().unwrap_or(1.0) } }
    /// Swaps a texture's storage for one of another scale, keeping the picture. Happens when the game reuses memory for something else.
    unsafe fn rescale(&mut self, key: (u64, u32, u32, u32), to: f32) {
        let Some(old) = self.tex.get(&key).map(|t| t.gl) else { return }; let from = self.zoom(old); if from == to { return } let Some(f) = format(key.1) else { return };
        let z = |v: u32, s: f32| (v.max(1) as f32 * s).round() as i32; let mut g = 0; gl::CreateTextures(0x0DE1, 1, &mut g); gl::TextureStorage2D(g, 1, f.int, z(key.2, to), z(key.3, to)); gl::TextureParameteri(g, 0x813D, 0);
        if f.block == 1 && !matches!(key.1, 0x32..=0x36) { self.stretch(old, g, [0, 0, z(key.2, from), z(key.3, from)], [0, 0, z(key.2, to), z(key.3, to)]) }
        for v in [self.alias.remove(&old), Some(old)].into_iter().flatten() { gl::DeleteTextures(1, &v); self.zoom.remove(&v); self.layers.remove(&v); self.views.retain(|k, _| k.0 != v); self.bound.tex.retain(|_, x| x.0 != v) }
        self.layers.insert(g, 1); if to != 1.0 { self.zoom.insert(g, to); } self.tex.get_mut(&key).unwrap().gl = g;
    }
    /// Copies the rectangle `a` (x0, y0, x1, y1) of one colour texture over `b` of another.
    unsafe fn stretch(&mut self, from: u32, to: u32, a: [i32; 4], b: [i32; 4]) {
        if self.copy[0] == 0 { gl::CreateFramebuffers(2, self.copy.as_mut_ptr()) } let [r, d] = self.copy; gl::NamedFramebufferTexture(r, 0x8CE0, from, 0); gl::NamedFramebufferTexture(d, 0x8CE0, to, 0);
        let same = (a[2] - a[0]).abs() == (b[2] - b[0]).abs() && (a[3] - a[1]).abs() == (b[3] - b[1]).abs();
        gl::Disable(0x0C11); gl::BlitNamedFramebuffer(r, d, a[0], a[1], a[2], a[3], b[0], b[1], b[2], b[3], 0x4000, if same { 0x2600 } else { 0x2601 }); gl::Enable(0x0C11);
    }
    /// Sends the game's viewports and scissors, in the scale of the bound target.
    unsafe fn views(&mut self) {
        if !std::mem::take(&mut self.views_dirty) { return } let k = self.cur;
        if k == 1.0 { gl::ViewportArrayv(0, 16, self.vp.as_ptr() as _); gl::ScissorArrayv(0, 16, self.sc.as_ptr() as _); return }
        let v = self.vp.map(|v| v.map(|x| x * k)); let s = self.sc.map(|[x, y, w, h]| { let e = |v: i32| (v.min(16384) as f32 * k).round() as i32; [e(x), e(y), e(x.saturating_add(w)) - e(x), e(y.saturating_add(h)) - e(y)] });
        gl::ViewportArrayv(0, 16, v.as_ptr() as _); gl::ScissorArrayv(0, 16, s.as_ptr() as _);
    }
    unsafe fn texture(&mut self, o: &Obj, target: bool) -> u32 {
        let key = (o.ptr, o.fmt, o.w, o.h); let dynamic = o.stride != 0; let zoom = if target && o.w >= 640 && o.h >= 360 { self.scale } else { 1.0 };
        if target && self.scale != 1.0 { self.rescale(key, zoom) }
        if let Some(t) = self.tex.get_mut(&key) { if target { t.target = true } if target || t.gen == o.gen && (t.target || !dynamic) { t.gen = o.gen; return t.gl } t.target = false }
        else if !target { if let Some((k, x)) = self.tex.iter().find(|(k, x)| x.target && k.0 == o.ptr && x.gen == o.gen) { if (k.2, k.3) == (o.w, o.h) { return x.gl } } }
        let Some(f) = format(o.fmt) else { self.warn(format!("unsupported texture format {:#x}", o.fmt)); return self.white };
        if !target && self.scale != 1.0 { self.rescale(key, 1.0) } // about to take the game's own pixels
        let (w, h) = (o.w.max(1), o.h.max(1)); let levels = if target { 1 } else { o.levels.max(1) }; let layers = if o.target == 4 && !target { o.d.max(1) } else { 1 };
        let t = match self.tex.get(&key) { Some(t) => t.gl, None => { let mut t = 0; if layers > 1 { gl::CreateTextures(0x8C1A, 1, &mut t); gl::TextureStorage3D(t, levels as i32, f.int, w as i32, h as i32, layers as i32) } else { gl::CreateTextures(0x0DE1, 1, &mut t); let z = |v: u32| (v as f32 * zoom).round() as i32; gl::TextureStorage2D(t, levels as i32, f.int, z(w), z(h)); if zoom != 1.0 { self.zoom.insert(t, zoom); } } gl::TextureParameteri(t, 0x813D, levels as i32 - 1); self.layers.insert(t, layers); self.tex.insert(key, Tex { gl: t, gen: 0, target, hash: 0 }); t } };
        let clock = std::time::Instant::now(); if !target {
            let (bpp, mut at, mut buf) = (f.bytes as usize, o.ptr, vec![]);
            for (z, l) in (0..layers).flat_map(|z| (0..levels).map(move |l| (z, l))) { let (lw, lh) = ((w >> l).max(1), (h >> l).max(1)); let (bw, bh) = (lw.div_ceil(f.block) as usize, lh.div_ceil(f.block) as usize);
                let g = shrink(bh, if l == 0 { o.block } else { shrink(bh, o.block) }); let g = if l == 0 { o.block } else { g };
                let pix = if dynamic { let s = self.mem.get(at, o.stride as usize * bh); if s.is_empty() { vec![] } else { let hs = hash(s); let e = self.tex.get_mut(&key).unwrap(); if e.hash == hs && e.gen == o.gen { return t } e.hash = hs; (0..bh).flat_map(|y| s[y * o.stride as usize..][..bw * bpp].iter().copied()).collect() } }
                    else { let n = level_size(bw, bh, bpp, g); let s = self.mem.once(at, n, &mut buf); at += n as u64; if s.is_empty() { vec![] } else { deswizzle(s, bw, bh, bpp, g) } };
                if pix.is_empty() { self.warn(format!("texture without data {:#x} {}x{} fmt {:#x}", o.ptr, w, h, o.fmt)); break }
                if layers > 1 { if f.block == 4 { gl::CompressedTextureSubImage3D(t, l as i32, 0, 0, z as i32, lw as i32, lh as i32, 1, f.int, pix.len() as i32, pix.as_ptr() as _) } else { gl::TextureSubImage3D(t, l as i32, 0, 0, z as i32, lw as i32, lh as i32, 1, f.fmt, f.ty, pix.as_ptr() as _) } }
                else if f.block == 4 { gl::CompressedTextureSubImage2D(t, l as i32, 0, 0, lw as i32, lh as i32, f.int, pix.len() as i32, pix.as_ptr() as _) } else { gl::TextureSubImage2D(t, l as i32, 0, 0, lw as i32, lh as i32, f.fmt, f.ty, pix.as_ptr() as _) } }
        }
        crate::perf::TEXTURE.fetch_add(clock.elapsed().as_micros() as u64, SeqCst); let e = self.tex.get_mut(&key).unwrap(); e.gen = o.gen; e.target |= target; t
    }
    /// The same storage seen as a 2D array or as a plain 2D texture, whichever the shader samples.
    unsafe fn shaped(&mut self, g: u32, o: &Obj, array: bool) -> u32 {
        let Some(&n) = self.layers.get(&g) else { return g }; if (n > 1) == array { return g }
        if let Some(v) = self.alias.get(&g) { return *v } let Some(f) = format(o.fmt) else { return g };
        let mut v = 0; gl::GenTextures(1, &mut v); gl::TextureView(v, if array { 0x8C1A } else { 0x0DE1 }, g, f.int, 0, 1, 0, if array { n } else { 1 }); self.alias.insert(g, v); v
    }
    /// Texture about to receive a copy: keep its present contents, then treat the GL copy as the truth.
    unsafe fn owned(&mut self, o: &Obj) -> u32 { let g = self.texture(o, false); if let Some(t) = self.tex.get_mut(&(o.ptr, o.fmt, o.w, o.h)) { t.target = true } g }
    /// Copies a rectangle `[from x, y, to x, y, width, height]` with its rows in reverse order, leaving the bound target alone.
    unsafe fn mirror(&mut self, from: u32, to: u32, [x, y, tx, ty, w, h]: [i32; 6]) {
        if self.copy[0] == 0 { gl::CreateFramebuffers(2, self.copy.as_mut_ptr()) } let [r, d] = self.copy; gl::NamedFramebufferTexture(r, 0x8CE0, from, 0); gl::NamedFramebufferTexture(d, 0x8CE0, to, 0);
        gl::Disable(0x0C11); gl::BlitNamedFramebuffer(r, d, x, y, x + w, y + h, tx, ty + h, tx + w, ty, 0x4000, 0x2600); gl::Enable(0x0C11);
    }
    unsafe fn sampler(&mut self, s: &Obj) -> u32 {
        if let Some(x) = self.samp.get(&s.samp) { return *x } let mut x = 0; gl::CreateSamplers(1, &mut x); let p = s.samp;
        let wrap = |v: u32| match v { 1 => 0x2901, 6 => 0x8370, 3 | 2 => 0x8743, 5 => 0x812D, _ => 0x812F };
        gl::SamplerParameteri(x, 0x2801, [0x2600, 0x2601, 0x2700, 0x2701, 0x2702, 0x2703][p[0].min(5) as usize]); gl::SamplerParameteri(x, 0x2800, 0x2600 + (p[1] & 1) as i32);
        for (k, n) in [0x2802, 0x2803, 0x8072].iter().enumerate() { gl::SamplerParameteri(x, *n, wrap(p[2 + k])) } self.samp.insert(p, x); x
    }
    /// Copies a program's shaders out of the game's memory; None if something is missing.
    fn stages(&mut self, sh: &[[u64; 2]; 3]) -> Result<Vec<Stage>, String> {
        let mut v = vec![]; for &[data, ctl] in sh { if data == 0 { continue }
            let c = self.mem.get(ctl, 0x710); if c.len() < 0x710 { return Err(format!("missing shader control {ctl:#x}")) } let w = |o: usize| u32::from_le_bytes(c[o..o + 4].try_into().unwrap()); let (len, cl, co) = (w(0x6f8) as usize, w(0x6fc) as usize, w(0x700));
            let code = self.mem.get(data, len + 0x30).to_vec(); if code.is_empty() { return Err(format!("shader {data:#x}: no code")) } let k = if cl > 0 { self.mem.get(data + co as u64, cl).to_vec() } else { vec![] }; if k.len() < cl { return Err(format!("shader {data:#x}: no constants")) } v.push(Stage { data, co, code, k }) }
        Ok(v)
    }
    /// Makes sure a program exists; true if it had to be compiled. The game recreates the same programs, at other addresses, on every scene change.
    unsafe fn program(&mut self, key: (u64, u64), sh: &[[u64; 2]; 3]) -> bool {
        if self.progs.contains_key(&key) { return false }
        let v = match self.stages(sh) { Ok(v) => v, Err(e) => { self.warn(e); self.progs.insert(key, Rc::default()); return false } }; let (p, new) = self.build(&v, true); self.progs.insert(key, p); new
    }
    /// Compiles a program, or adapts an equal one to these addresses. `keep` stores new ones for the next session.
    unsafe fn build(&mut self, v: &[Stage], keep: bool) -> (Rc<Prog>, bool) {
        let id = digest(v);
        if let Some(p) = self.same.get(&id) { let mut p = Prog::clone(p);
            for c in &mut p.consts { if let Some(i) = p.code.iter().position(|x| x.0 == c.0 / 14) { c.1 = v[i].data + v[i].co as u64 } } for (x, s) in p.code.iter_mut().zip(v) { x.1 = s.data }
            return (Rc::new(p), false) }
        let p = gl::CreateProgram(); let mut r = Prog { gl: p, ..Default::default() }; let mut ok = true; let mut all = Vec::new();
        for Stage { data, co, code, k } in v { let (data, cl) = (*data, k.len());
            let s = match code.get(0x30..).ok_or("no code".to_string()).and_then(|d| shader::translate(d, k)) { Ok(s) => s, Err(e) => { self.warn(format!("shader {data:#x}: {e}")); ok = false; continue } };
            if !s.unknown.is_empty() { self.warn(format!("shader {data:#x} {:?}: not translated {:?}", s.stage, s.unknown)) }
            all.push((data, *co, cl, s))
        }
        let mut order: Vec<usize> = (0..all.len()).collect(); order.sort_by_key(|i| match all[*i].3.stage { shader::Stage::Vertex => 0, shader::Stage::Geometry => 1, _ => 2 });
        for w in order.windows(2) { let wanted = all[w[1]].3.inputs.clone(); all[w[0]].3.provide(&wanted) }
        for (data, co, cl, s) in all {
            let (st, ty) = match s.stage { shader::Stage::Vertex => (0, 0x8B31), shader::Stage::Geometry => (1, 0x8DD9), _ => (2, 0x8B30) };
            if s.global { r.global.push(st) } r.lines |= st == 1; r.code.push((st, data));
            if st == 0 { for i in &s.inputs { r.inputs |= 1 << i } }
            for (i, n) in &s.cbufs { if *i == 1 { r.consts.push((st * 14 + 1, data + co as u64, cl)) } r.ubo.push((st * 14 + i, n.div_ceil(4).max(1) * 16)) }
            for (k, i) in s.textures.iter().enumerate() { r.tex.push((st * 16 + k as u32, st << 16 | i, s.arrays.contains(i))) }
            let src = s.glsl.replace("INPUT_PRIMITIVE", "lines"); if let Some(d) = std::env::var_os("GC_GLSL") { let _ = std::fs::create_dir_all(&d); let _ = std::fs::write(Path::new(&d).join(format!("{data:x}_{st}.glsl")), &src); }
            let g = gl::CreateShader(ty); let q = src.as_ptr(); let l = src.len() as i32; gl::ShaderSource(g, 1, &q, &l); gl::CompileShader(g); let mut v = 0; gl::GetShaderiv(g, 0x8B81, &mut v);
            if v == 0 { let mut b = vec![0u8; 2000]; let mut n = 0; gl::GetShaderInfoLog(g, 2000, &mut n, b.as_mut_ptr()); self.warn(format!("GLSL {data:#x}: {}", String::from_utf8_lossy(&b[..n as usize]))); ok = false }
            gl::AttachShader(p, g); gl::DeleteShader(g);
        }
        gl::LinkProgram(p); let mut l = 0; gl::GetProgramiv(p, 0x8B82, &mut l); if l == 0 { let mut b = vec![0u8; 2000]; let mut n = 0; gl::GetProgramInfoLog(p, 2000, &mut n, b.as_mut_ptr()); self.warn(format!("link: {}", String::from_utf8_lossy(&b[..n as usize]))); ok = false }
        if !ok { r.gl = 0 } let r = Rc::new(r); if ok { self.same.insert(id, r.clone()); if keep { if let Some(f) = &mut self.store { let _ = f.write_all(&pack(v)); } } } (r, true)
    }
    /// Builds a program before it is needed. The driver finishes its work only at the first draw, so one is made into a 1x1 picture.
    unsafe fn warm_up(&mut self, p: &Prog) {
        if p.gl == 0 { return }
        if self.warm == 0 { let mut t = 0; gl::CreateTextures(0x0DE1, 1, &mut t); gl::TextureStorage2D(t, 1, 0x8058, 1, 1); gl::CreateFramebuffers(1, &mut self.warm); gl::NamedFramebufferTexture(self.warm, 0x8CE0, t, 0) }
        gl::UseProgram(p.gl); gl::BindFramebuffer(0x8D40, self.warm);
        for &(b, n) in &p.ubo { gl::BindBufferRange(0x8A11, b, self.buf, 0, (n as usize).min(65536) as isize) } for &(u, ..) in &p.tex { gl::BindTextureUnit(u, self.white); gl::BindSampler(u, 0) }
        for i in 0..16 { gl::DisableVertexAttribArray(i) } gl::DrawArraysInstancedBaseInstance(if p.lines { 1 } else { 4 }, 0, 3, 1, 0); gl::Flush(); let _ = gl::GetError(); self.bound = Bound::default();
    }
    unsafe fn prepare(&mut self, w: Todo) { match w {
        Todo::Game(key, sh) => if self.program(key, &sh) { let p = self.progs[&key].clone(); self.warm_up(&p) },
        Todo::Stored(v) => { let (p, new) = self.build(&v, false); if new { self.warm_up(&p) } } } }

    unsafe fn bind_targets(&mut self, st: &State, t: &Tables) -> (u32, u32) {
        let mut size = (0, 0); let mut bufs = [0u32; 8]; let mut cur = 1.0;
        for i in 0..8 { let x = st.targets.get(i).copied().unwrap_or(0); let g = match t.objs.get(&x) { Some(o) if x != 0 => { size = (o.w, o.h); let g = self.texture(o, true); cur = self.zoom(g); g } _ => 0 }; gl::NamedFramebufferTexture(self.fbo, 0x8CE0 + i as u32, g, 0); bufs[i] = if g != 0 { 0x8CE0 + i as u32 } else { 0 } }
        let (g, f) = match t.objs.get(&st.depth) { Some(o) if st.depth != 0 => { let g = self.texture(o, true); if size.0 == 0 { size = (o.w, o.h); cur = self.zoom(g) } (g, o.fmt) } _ => (0, 0) }; let ds = matches!(f, 0x35 | 0x36); if cur != self.cur { self.cur = cur; self.views_dirty = true }
        gl::NamedFramebufferTexture(self.fbo, 0x8D00, g, 0); gl::NamedFramebufferTexture(self.fbo, 0x8D20, if ds { g } else { 0 }, 0);
        gl::NamedFramebufferDrawBuffers(self.fbo, 8, bufs.as_ptr()); gl::BindFramebuffer(0x8D40, self.fbo); let s = gl::CheckNamedFramebufferStatus(self.fbo, 0x8D40); if s != 0x8CD5 && size.0 != 0 { self.warn(format!("framebuffer incompleto {s:#x}")) } size
    }

    pub unsafe fn run(&mut self, cmds: &[Cmd], blob: &[u8], t: &Tables) {
        self.win.pump(); let mut st = State { smask: [255; 2], svmask: [255; 2], ..Default::default() }; let u32s = |c: &Cmd| -> Vec<u32> { blob[c.a[0] as usize..][..c.n as usize * 4].chunks(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect() };
        let u64s = |c: &Cmd| -> Vec<u64> { blob[c.a[0] as usize..][..c.n as usize * 8].chunks(8).map(|b| u64::from_le_bytes(b.try_into().unwrap())).collect() };
        gl::ClipControl(0x8CA1 + ORIGIN.load(SeqCst), 0x935E + DEPTH.load(SeqCst)); gl::Enable(0x0C11); gl::Disable(0x0B44); let fv = |x: u64| f32::from_bits(x as u32); let mut dirty = true; let mut stride = 0usize;
        for c in cmds { match c.op {
            Op::Program => st.prog = c.a[0], Op::Ubo => { st.ubo.insert(c.a[0] as u32 * 14 + c.a[1] as u32 + 3, (c.a[2], c.a[3] as usize)); } Op::Ssbo => { st.ssbo.insert((c.a[0] as u32, c.a[1] as u32), (c.a[2], c.a[3] as usize)); } Op::Tex => { st.tex.insert((c.a[0] as u32) << 16 | c.a[1] as u32, c.a[2]); }
            Op::Vbo => st.vbo[c.a[0] as usize & 15] = (c.a[1], c.a[2] as usize), Op::Attribs => st.attr = u32s(c), Op::Streams => st.stream = u64s(c),
            Op::Targets => { let v = u64s(c); st.depth = v[c.n as usize - 1]; st.targets = v[..c.n as usize - 1].to_vec(); dirty = true }
            Op::Viewports => { for (k, v) in u32s(c).chunks_exact(4).enumerate() { if let Some(p) = self.vp.get_mut(c.a[1] as usize + k) { for i in 0..4 { p[i] = f32::from_bits(v[i]) } } } self.views_dirty = true } Op::Scissors => { for (k, v) in u32s(c).chunks_exact(4).enumerate() { if let Some(p) = self.sc.get_mut(c.a[1] as usize + k) { for i in 0..4 { p[i] = v[i] as i32 } } } self.views_dirty = true }
            Op::DepthRange => gl::DepthRangef(fv(c.a[0]), fv(c.a[1])),
            Op::Blend => { let b = c.a[0].to_le_bytes(); let i = b[0] as u32; let f = |v: u8| match v { 1 => 0, 2 => 1, 3..=11 => 0x0300 + v as u32 - 3, 0x10 => 0x88F9, 0x11 => 0x88FA, 0x12 => 0x8589, 0x13 => 0x88FB, 0x61..=0x64 => 0x8001 + v as u32 - 0x61, _ => 1 }; let e = |v: u8| [0x8006, 0x8006, 0x800A, 0x800B, 0x8007, 0x8008][v.min(5) as usize]; gl::BlendFuncSeparatei(i, f(b[1]), f(b[2]), f(b[3]), f(b[4])); gl::BlendEquationSeparatei(i, e(b[5]), e(b[6])) }
            Op::BlendColor => gl::BlendColor(fv(c.a[0]), fv(c.a[1]), fv(c.a[2]), fv(c.a[3])), Op::Color => for i in 0..8 { if c.a[0] >> i & 1 != 0 { gl::Enablei(0x0BE2, i) } else { gl::Disablei(0x0BE2, i) } },
            Op::Mask => for i in 0..8 { let m = c.a[0] >> (4 * i); let b = |k: u32| (m >> k & 1) as u8; gl::ColorMaski(i, b(0), b(1), b(2), b(3)) },
            Op::Depth => { st.ds = c.a[0]; let s = c.a[0]; let en = |on: bool, cap| if on { gl::Enable(cap) } else { gl::Disable(cap) }; en(s & 1 != 0, 0x0B71); gl::DepthMask((s >> 1 & 1) as u8); en(s & 4 != 0, 0x0B90); let d = (s >> 8 & 15) as u32; if d != 0 { gl::DepthFunc(0x01FF + d) } self.stencil(&st) }
            Op::StencilRef => { for f in 0..2 { if c.a[0] >> f & 1 != 0 { st.sref[f] = c.a[1] as u32 } } self.stencil(&st) } Op::StencilValueMask => { for f in 0..2 { if c.a[0] >> f & 1 != 0 { st.svmask[f] = c.a[1] as u32 } } self.stencil(&st) }
            Op::StencilMask => for f in 0..2 { if c.a[0] >> f & 1 != 0 { st.smask[f] = c.a[1] as u32; gl::StencilMaskSeparate([0x0404, 0x0405][f], c.a[1] as u32) } },
            Op::Polygon => { let p = c.a[0]; match p & 3 { 0 => gl::Disable(0x0B44), k => { gl::Enable(0x0B44); gl::CullFace([0, 0x0404, 0x0405, 0x0408][k as usize]) } } gl::FrontFace(0x0900 + (p >> 2 & 1) as u32); gl::PolygonMode(0x0408, 0x1B00 + (p >> 3 & 3).min(2) as u32) }
            Op::PolyOffset => gl::PolygonOffset(fv(c.a[0]), fv(c.a[1])),
            Op::ClearColor => { // clears one texture; honour neither scissor nor masks, as NVN does for ClearTexture
                if let Some(o) = t.objs.get(&c.a[0]) { let g = self.texture(o, true); let v = [fv(c.a[1]), fv(c.a[2]), fv(c.a[3]), fv(c.a[4])]; for k in 0..8 { gl::NamedFramebufferTexture(self.fbo, 0x8CE0 + k, if k == 0 { g } else { 0 }, 0) } gl::NamedFramebufferTexture(self.fbo, 0x8D00, 0, 0); gl::NamedFramebufferTexture(self.fbo, 0x8D20, 0, 0); let b = 0x8CE0u32; gl::NamedFramebufferDrawBuffers(self.fbo, 1, &b);
                    gl::Disable(0x0C11); gl::ColorMaski(0, 1, 1, 1, 1); gl::ClearNamedFramebufferfv(self.fbo, 0x1800, 0, v.as_ptr()); gl::Enable(0x0C11); dirty = true } }
            Op::ClearDepth => { if dirty { self.bind_targets(&st, t); dirty = false } self.views(); gl::DepthMask(c.a[1] as u8 & 1); gl::ClearDepthf(fv(c.a[0])); gl::ClearStencil(c.a[2] as i32); for f in [0x0404, 0x0405] { gl::StencilMaskSeparate(f, c.a[3] as u32) } gl::Clear(if c.a[1] & 1 != 0 { 0x100 } else { 0 } | if c.a[3] != 0 { 0x400 } else { 0 });
                gl::DepthMask((st.ds >> 1 & 1) as u8); for f in 0..2 { gl::StencilMaskSeparate([0x0404, 0x0405][f], st.smask[f]) } }
            Op::DrawArrays | Op::DrawElements => { if dirty { self.bind_targets(&st, t); dirty = false } self.views(); self.draw(c, &st, t) }
            Op::CopyStride => stride = c.a[0] as usize,
            Op::CopyTexTex => if let (Some(s), Some(d)) = (t.objs.get(&c.a[0]).copied(), t.objs.get(&c.a[1]).copied()) {
                if c.a[8] != c.a[6] << 32 | c.a[7] & 0xffff_ffff { self.warn(format!("scaled texture copy {}x{} -> {}x{}", c.a[6], c.a[7], c.a[8] >> 32, c.a[8] as u32)) }
                let (g, h) = (self.texture(&s, false), self.owned(&d)); let v = |i: usize| c.a[i] as i32; let opt = c.a[7] >> 32; if opt & !8 != 0 { self.warn(format!("texture copy with options {opt:#x}")) }
                let (a, b) = (self.zoom(g), self.zoom(h));
                if a != 1.0 || b != 1.0 { let r = |x: i32, y: i32, k: f32| [x, y, x + v(6), y + v(7)].map(|v| (v as f32 * k).round() as i32); let mut d = r(v(4), v(5), b); if opt & 8 != 0 { d.swap(1, 3) } self.stretch(g, h, r(v(2), v(3), a), d); continue }
                // Option 8 mirrors top to bottom: the game uses it on pictures it composed upside down.
                if opt & 8 != 0 { self.mirror(g, h, [v(2), v(3), v(4), v(5), v(6), v(7)]); continue }
                gl::CopyImageSubData(g, 0x0DE1, 0, v(2), v(3), 0, h, 0x0DE1, 0, v(4), v(5), 0, v(6), v(7), 1) },
            Op::CopyBufTex => if let Some(d) = t.objs.get(&c.a[1]).copied() { let h = self.owned(&d); if let Some(f) = format(d.fmt) {
                let (w, hh) = (c.a[4] as usize, c.a[5] as usize); let (bw, bh, bpp) = (w.div_ceil(f.block as usize), hh.div_ceil(f.block as usize), f.bytes as usize); let row = if stride != 0 { stride } else { bw * bpp };
                let s = self.mem.get(c.a[0], row * (bh.max(1) - 1) + bw * bpp); if s.is_empty() { self.warn("buffer copy without data".into()); continue }
                let p: Vec<u8> = (0..bh).flat_map(|y| s[y * row..][..bw * bpp].iter().copied()).collect(); let (x, y) = (c.a[2] as i32, c.a[3] as i32);
                if f.block == 4 { gl::CompressedTextureSubImage2D(h, 0, x, y, w as i32, hh as i32, f.int, p.len() as i32, p.as_ptr() as _) } else { gl::TextureSubImage2D(h, 0, x, y, w as i32, hh as i32, f.fmt, f.ty, p.as_ptr() as _) } } },
            Op::ClearTarget => { if dirty { self.bind_targets(&st, t); dirty = false } self.views(); let v = [fv(c.a[1]), fv(c.a[2]), fv(c.a[3]), fv(c.a[4])]; gl::ClearNamedFramebufferfv(self.fbo, 0x1800, c.a[0] as i32, v.as_ptr()) }
        } }
        let e = gl::GetError(); if e != 0 { self.warn(format!("GL error {e:#x}")) }
        self.next_segment(); gl::Flush();
    }
    unsafe fn stencil(&self, st: &State) { let s = st.ds; let f = |v: u64| if v == 0 { 0x0207 } else { 0x01FF + v as u32 }; let op = |v: u64| [0x1E00, 0x1E00, 0, 0x1E01, 0x1E02, 0x1E03, 0x150A, 0x8507, 0x8508][(v & 15).min(8) as usize];
        for k in 0..2 { let face = [0x0404, 0x0405][k]; gl::StencilFuncSeparate(face, f(s >> (16 + 8 * k) & 15), st.sref[k] as i32, st.svmask[k]); let o = s >> (32 + 16 * k); gl::StencilOpSeparate(face, op(o), op(o >> 4), op(o >> 8)) } }
    unsafe fn draw(&mut self, c: &Cmd, st: &State, t: &Tables) {
        if c.a[2] == 0 { return } self.make_room();
        let Some(po) = t.objs.get(&st.prog) else { return self.warn(format!("unknown program {:#x}", st.prog)) }; let key = (st.prog, po.gen); if !self.progs.contains_key(&key) { crate::perf::time(&crate::perf::SHADER, || self.program(key, &po.sh)); }
        let p = self.progs[&key].clone(); let Prog { gl: g, tex: texs, ubo: ubos, consts, inputs, global, .. } = &*p; let (g, inputs) = (*g, *inputs); if g == 0 { return } if self.bound.prog != g { gl::UseProgram(g); self.bound.prog = g }
        for &s in global { // driver bank: one descriptor per storage buffer, holding the fake address that `LDG` decodes
            let o = self.at.next_multiple_of(self.ubo_align); if o + 0x800 > (self.seg + 1) * SEG { return } let p = self.ring.add(o) as *mut u32; std::ptr::write_bytes(p, 0, 0x200); self.at = o + 0x800;
            for i in 0..4 { let Some(&(a, n)) = st.ssbo.get(&(s, i)) else { continue }; let d = p.add((0x110 + [0, 0x300, 0x400][s as usize] + 16 * i as usize) / 4); *d = i << 28; *d.add(2) = n as u32;
                if let Some(q) = self.upload(a, n) { gl::BindBufferRange(0x90D2, s * 4 + i, self.buf, q as isize, n.next_multiple_of(4) as isize) } }
            gl::BindBufferRange(0x8A11, s * 14, self.buf, o as isize, 0x800); self.bound.ubo.remove(&(s * 14));
        }
        for &(b, need) in ubos { if b % 14 == 0 && global.contains(&(b / 14)) { continue } let (a, n) = if let Some(k) = consts.iter().find(|k| k.0 == b) { (k.1, k.2) } else { st.ubo.get(&b).copied().unwrap_or((0, 0)) }; if n == 0 { self.warn(format!("uniform {b} without data")); continue }
            // Uniform sizes behave as if rounded up to 256 bytes on the console, and the game relies on it.
            let full = n.next_multiple_of(256); let n = if self.mem.get(a, full).is_empty() { n } else { full };
            if let Some(o) = self.upload(a, n) { if self.bound.ubo.insert(b, (o, need)) != Some((o, need)) { gl::BindBufferRange(0x8A11, b, self.buf, o as isize, (need as usize).min(65536) as isize) } } }
        for &(u, k, array) in texs { let slot = (k & 0xffff_0000) | (k & 0xffff).wrapping_sub(8) / TEX_STEP; let h = st.tex.get(&slot).copied().unwrap_or(0); let (ti, si) = ((h & 0xfffff) as u32, (h >> 20) as u32);
            let g = match t.texs.get(&ti) { Some((o, swz)) => { let g = self.texture(o, false); let g = self.shaped(g, o, array); for (i, p) in [0x8E42, 0x8E43, 0x8E44, 0x8E45].iter().enumerate() { let s = swz >> (4 * i) & 15; if self.views.get(&(g, i as u32)) != Some(&s) { self.views.insert((g, i as u32), s); gl::TextureParameteri(g, *p, [0, 1, 0x1903, 0x1904, 0x1905, 0x1906][s.min(5) as usize]) } } g } None => { self.warn(format!("texture {ti} not registered (slot {slot:#x})")); self.white } };
            let s = match t.samps.get(&si) { Some(s) => self.sampler(s), None => 0 }; if self.bound.tex.insert(u, (g, s)) != Some((g, s)) { gl::BindTextureUnit(u, g); gl::BindSampler(u, s) } }
        if !matches!(&self.bound.attr, Some((n, a)) if *n == inputs && *a == st.attr) { self.bound.attr = Some((inputs, st.attr.clone())); for i in 0..16u32 { let on = inputs >> i & 1 != 0 && (i as usize) < st.attr.len(); if !on { gl::DisableVertexAttribArray(i); gl::VertexAttrib4f(i, 0.0, 0.0, 0.0, 1.0); continue }
            let a = st.attr[i as usize]; let (f, off, s) = (a & 255, a >> 8 & 0x3fff, a >> 22 & 15); let (n, ty, z) = match f { 0xa..=0xc => (1, 0x1406, 0), 0x17 | 0x18 => (2, 0x1406, 0), 0x23 | 0x24 => (3, 0x1406, 0), 0x2f | 0x30 => (4, 0x1406, 0), /* 32-bit integers: shaders read the raw bits */ 0x16 => (2, 0x1406, 0), 0x22 => (3, 0x1406, 0), 0x2e => (4, 0x1406, 0), 0x25 => (4, 0x1401, 1), 0x26 => (4, 0x1400, 1), 0x29 => (4, 0x140B, 0), 0x11 => (2, 0x140B, 0), 0x12 => (2, 0x1403, 1), 0x13 => (2, 0x1402, 1), 0x2a => (4, 0x1403, 1), 0x2b => (4, 0x1402, 1), 0xd => (2, 0x1401, 1), 1 => (1, 0x1401, 1), _ => { self.warn(format!("vertex format {f:#x}: attr {i} offset {off} stream {s} stride {:?}", st.stream.get(s as usize))); (4, 0x1406, 0) } };
            gl::EnableVertexAttribArray(i); gl::VertexAttribFormat(i, n, ty, z, off); gl::VertexAttribBinding(i, s) } }
        let used = (0..16.min(st.attr.len())).filter(|i| inputs >> i & 1 != 0).fold(0u32, |m, i| m | 1 << (st.attr[i] >> 22 & 15));
        for s in (0..16u32).filter(|s| used >> s & 1 != 0) { let (va, vn) = st.vbo[s as usize]; let sd = st.stream.get(s as usize).copied().unwrap_or(0); if vn == 0 { self.warn(format!("vertices without a buffer (stream {s})")); return } let Some(o) = self.upload(va, vn) else { return };
            if self.bound.vbo.insert(s, (o, sd)) != Some((o, sd)) { gl::BindVertexBuffer(s, self.buf, o as isize, sd as u32 as i32); gl::VertexBindingDivisor(s, (sd >> 32) as u32) } }
        if c.op == Op::DrawArrays { gl::DrawArraysInstancedBaseInstance(c.a[0] as u32, c.a[1] as i32, c.a[2] as i32, c.a[5] as i32, c.a[6] as u32) }
        else { let sz = 1usize << c.a[1]; if let Some(o) = self.upload(c.a[3], c.a[2] as usize * sz) { gl::DrawElementsInstancedBaseVertexBaseInstance(c.a[0] as u32, c.a[2] as i32, [0x1401, 0x1403, 0x1405][c.a[1].min(2) as usize], o, c.a[5] as i32, c.a[4] as i32, c.a[6] as u32) } }
    }
    pub unsafe fn present(&mut self, o: &Obj) {
        let g = self.texture(o, true); let (w, h) = self.win.size(); if w == 0 { return } let z = self.zoom(g); let (tw, th) = ((o.w as f32 * z).round() as i32, (o.h as f32 * z).round() as i32);
        for k in 0..8 { gl::NamedFramebufferTexture(self.fbo, 0x8CE0 + k, if k == 0 { g } else { 0 }, 0) } gl::NamedFramebufferTexture(self.fbo, 0x8D00, 0, 0); gl::NamedFramebufferTexture(self.fbo, 0x8D20, 0, 0); gl::NamedFramebufferReadBuffer(self.fbo, 0x8CE0);
        let mut win = None; if let Some(p) = self.shot.take() { win = Some(p.replace(".png", "-window.png")); let mut b = vec![0u8; (tw * th * 4) as usize]; gl::BindFramebuffer(0x8CA8, self.fbo); gl::ReadPixels(0, 0, tw, th, 0x1908, 0x1401, b.as_mut_ptr() as _); png(&p, tw as usize, th as usize, &b); log!("screenshot saved to {p}") }
        let s = (w as f32 / tw as f32).min(h as f32 / th as f32); let (vw, vh) = ((tw as f32 * s) as i32, (th as f32 * s) as i32); let (x, y) = ((w - vw) / 2, (h - vh) / 2);
        gl::Disable(0x0C11); gl::BindFramebuffer(0x8D40, 0); gl::ColorMaski(0, 1, 1, 1, 1); gl::Clear(0x4000); gl::BlitNamedFramebuffer(self.fbo, 0, 0, 0, tw, th, x, y, x + vw, y + vh, 0x4000, 0x2601); self.meter.draw(w, h); self.views_dirty = true;
        if let Some(p) = win { let mut b = vec![0u8; (w * h * 4) as usize]; gl::BindFramebuffer(0x8CA8, 0); gl::ReadPixels(0, 0, w, h, 0x1908, 0x1401, b.as_mut_ptr() as _); png(&p, w as usize, h as usize, &b) } // what the window really shows
        self.win.swap(); self.win.pump();
    }
}
/// GC_FPS=1: frames per second over the picture; 2: also the average and the longest time between frames. GC_FPS_AT=0..3: which corner.
struct Meter { mode: u8, at: u8, last: std::time::Instant, since: std::time::Instant, n: u32, worst: f64, text: String }
impl Meter {
    fn new() -> Meter { let v = |k: &str| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(0); let t = std::time::Instant::now(); Meter { mode: v("GC_FPS"), at: v("GC_FPS_AT"), last: t, since: t, n: 0, worst: 0.0, text: String::new() } }
    /// Counts one frame; twice a second the text changes.
    fn tick(&mut self, now: std::time::Instant) {
        self.worst = self.worst.max((now - self.last).as_secs_f64() * 1e3); self.last = now; self.n += 1; let t = (now - self.since).as_secs_f64(); if t < 0.5 { return }
        self.text = format!("{:.0} FPS", self.n as f64 / t); if self.mode > 1 { self.text += &format!("  {:.1} MS  MAX {:.0}", t * 1e3 / self.n as f64, self.worst) }
        (self.n, self.worst, self.since) = (0, 0.0, now);
    }
    /// Lit cells of the text in a 4x5 grid per letter, as horizontal runs `[x, y, width]` from the top left.
    fn cells(s: &str) -> Vec<[i32; 3]> {
        let mut v = vec![]; for (i, c) in s.chars().enumerate() {
            let g: [u8; 5] = match c { '0' => [7, 5, 5, 5, 7], '1' => [2, 6, 2, 2, 7], '2' => [7, 1, 7, 4, 7], '3' => [7, 1, 3, 1, 7], '4' => [5, 5, 7, 1, 1], '5' => [7, 4, 7, 1, 7], '6' => [7, 4, 7, 5, 7], '7' => [7, 1, 1, 2, 2], '8' => [7, 5, 7, 5, 7], '9' => [7, 5, 7, 1, 7],
                'F' => [7, 4, 6, 4, 4], 'P' => [7, 5, 7, 4, 4], 'S' => [7, 4, 7, 1, 7], 'M' => [5, 7, 7, 5, 5], 'A' => [2, 5, 7, 5, 5], 'X' => [5, 5, 2, 5, 5], '.' => [0, 0, 0, 0, 2], _ => [0; 5] };
            for (y, r) in g.iter().enumerate() { let mut x = 0; while x < 3 { let n = (x..3).take_while(|k| r >> (2 - k) & 1 != 0).count() as i32; if n > 0 { v.push([i as i32 * 4 + x, y as i32, n]) } x += n.max(1) } } }
        v
    }
    /// Drawn with scissored clears of the window: no shader, no texture, nothing of the game's state but the scissor.
    unsafe fn draw(&mut self, w: i32, h: i32) {
        if self.mode == 0 { return } self.tick(std::time::Instant::now()); if self.text.is_empty() { return }
        let k = (h / 240).max(2); let (tw, th) = ((self.text.chars().count() as i32 * 4 - 1) * k, 5 * k); let (bw, bh) = (tw + 4 * k, th + 4 * k);
        let x0 = if self.at & 1 == 0 { 2 * k } else { w - bw - 2 * k }; let y0 = if self.at & 2 == 0 { h - bh - 2 * k } else { 2 * k }; gl::Enable(0x0C11);
        let fill = |x: i32, y: i32, w: i32, h: i32, c: [f32; 4]| { let r = [x, y, w, h]; gl::ScissorArrayv(0, 1, r.as_ptr()); gl::ClearNamedFramebufferfv(0, 0x1800, 0, c.as_ptr()) };
        fill(x0, y0, bw, bh, [0.04, 0.05, 0.09, 1.0]); for [x, y, n] in Meter::cells(&self.text) { fill(x0 + (2 + x) * k, y0 + bh - (3 + y) * k, n * k, k, [0.45, 1.0, 0.7, 1.0]) }
    }
}
/// Texture slots are spaced in words inside the driver constant bank.
const TEX_STEP: u32 = 2;

/// Minimal PNG writer (stored deflate); rows arrive bottom-up.
pub fn png(p: &str, w: usize, h: usize, rgba: &[u8]) {
    let mut raw = Vec::with_capacity((w * 3 + 1) * h); for y in (0..h).rev() { raw.push(0); for x in 0..w { raw.extend_from_slice(&rgba[(y * w + x) * 4..][..3]) } }
    let mut z = vec![0x78, 1]; let n = raw.chunks(65535).count(); for (i, c) in raw.chunks(65535).enumerate() { z.push((i + 1 == n) as u8); z.extend((c.len() as u16).to_le_bytes()); z.extend((!(c.len() as u16)).to_le_bytes()); z.extend(c) }
    let (mut a, mut b) = (1u32, 0u32); for x in &raw { a = (a + *x as u32) % 65521; b = (b + a) % 65521 } z.extend((b << 16 | a).to_be_bytes());
    let crc = |d: &[&[u8]]| { let mut c = !0u32; for s in d { for x in *s { c ^= *x as u32; for _ in 0..8 { c = c >> 1 ^ if c & 1 != 0 { 0xedb88320 } else { 0 } } } } !c };
    let mut o = b"\x89PNG\r\n\x1a\n".to_vec(); let mut ch = |t: &[u8], d: &[u8]| { o.extend((d.len() as u32).to_be_bytes()); o.extend(t); o.extend(d); o.extend(crc(&[t, d]).to_be_bytes()) };
    let mut hd = vec![]; hd.extend((w as u32).to_be_bytes()); hd.extend((h as u32).to_be_bytes()); hd.extend([8, 2, 0, 0, 0]); ch(b"IHDR", &hd); ch(b"IDAT", &z); ch(b"IEND", &[]); let _ = std::fs::write(p, o);
}

// ---- capture files: raw little-endian structs, only ever read back by this same build ----
fn raw<T: Copy>(v: &[T]) -> &[u8] { unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, std::mem::size_of_val(v)) } }
pub fn save(p: &str, cmds: &[Cmd], blob: &[u8], t: &Tables, mem: &BTreeMap<u64, Vec<u8>>, screen: &Obj) {
    let mut o: Vec<u8> = vec![]; let mut sec = |b: &[u8]| { o.extend((b.len() as u64).to_le_bytes()); o.extend(b) };
    let objs: Vec<(u64, Obj)> = t.objs.iter().map(|x| (*x.0, *x.1)).collect(); let tx: Vec<(u64, u64, Obj)> = t.texs.iter().map(|x| (*x.0 as u64, x.1 .1 as u64, x.1 .0)).collect(); let sm: Vec<(u64, Obj)> = t.samps.iter().map(|x| (*x.0 as u64, *x.1)).collect();
    sec(raw(cmds)); sec(blob); sec(raw(&objs)); sec(raw(&tx)); sec(raw(&sm)); sec(raw(&[*screen])); for (a, d) in mem { sec(&a.to_le_bytes()); sec(d) }
    match std::fs::File::create(p).and_then(|mut f| f.write_all(&o)) { Ok(_) => log!("frame captured to {p}: {} commands, {} MB", cmds.len(), o.len() >> 20), Err(e) => log!("capture failed: {e}") }
}
fn back<T: Copy>(b: &[u8]) -> Vec<T> { let n = b.len() / std::mem::size_of::<T>(); let mut v = Vec::with_capacity(n); unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), v.as_mut_ptr() as *mut u8, n * std::mem::size_of::<T>()); v.set_len(n) } v }
/// Redraws a captured frame into `png`; `times` > 0 also measures how long repeating it takes.
pub fn replay(p: &str, png: &str, times: u32) -> Result<(), String> {
    let d = std::fs::read(p).map_err(|e| e.to_string())?; let mut at = 0; let mut sec = || -> Option<&[u8]> { let n = u64::from_le_bytes(d.get(at..at + 8)?.try_into().unwrap()) as usize; at += 8 + n; d.get(at - n..at) };
    let e = "truncated capture"; let cmds: Vec<Cmd> = back(sec().ok_or(e)?); let blob = sec().ok_or(e)?.to_vec(); let objs: Vec<(u64, Obj)> = back(sec().ok_or(e)?); let tx: Vec<(u64, u64, Obj)> = back(sec().ok_or(e)?); let sm: Vec<(u64, Obj)> = back(sec().ok_or(e)?); let scr: Vec<Obj> = back(sec().ok_or(e)?);
    let mut m = BTreeMap::new(); while let (Some(a), Some(b)) = (sec(), sec()) { m.insert(u64::from_le_bytes(a.try_into().unwrap()), b.to_vec()); }
    let t = Tables { objs: objs.into_iter().collect(), texs: tx.into_iter().map(|x| (x.0 as u32, (x.2, x.1 as u32))).collect(), samps: sm.into_iter().map(|x| (x.0 as u32, x.1)).collect() };
    if std::env::var_os("GC_LIST").is_some() { let mut n: BTreeMap<String, u32> = BTreeMap::new(); for c in &cmds { *n.entry(format!("{:?}", c.op)).or_default() += 1 } eprintln!("{n:?}"); for c in &cmds { eprintln!("{:?} {} {:x?}", c.op, c.n, c.a) } }
    unsafe { let mut r = Renderer::new(Mem::File(m))?; r.run(&cmds, &blob, &t); r.shot = Some(png.into()); r.present(&scr[0]); gl::Finish();
        if times > 0 { let (mut cpu, mut all) = (vec![], vec![]); for _ in 0..times { let a = std::time::Instant::now(); r.run(&cmds, &blob, &t); cpu.push(a.elapsed().as_micros()); gl::Finish(); all.push(a.elapsed().as_micros()) } cpu.sort(); all.sort(); let k = times as usize / 2; println!("{p}: {} commands, CPU {} us, with the GPU {} us (medians)", cmds.len(), cpu[k], all[k]) } } Ok(())
}

// ---- render thread: owns the window and the GL context; submits are synchronous ----
enum Job { Prepare((u64, u64), [[u64; 2]; 3]), Run(Vec<Cmd>, Vec<u8>, u64), Present(Obj, u64) }
static JOBS: OnceLock<Mutex<(mpsc::Sender<Job>, mpsc::Receiver<()>)>> = OnceLock::new();
fn send(j: Job) { if let Some(m) = JOBS.get() { let g = m.lock().unwrap(); if g.0.send(j).is_ok() { let _ = g.1.recv(); } } }
pub fn submit(c: Vec<Cmd>, b: Vec<u8>) { if crate::perf::on() { crate::perf::DRAWS.fetch_add(c.iter().filter(|c| matches!(c.op, Op::DrawArrays | Op::DrawElements)).count() as u64, SeqCst); } let j = Job::Run(c, b, crate::nvn::frames() + 1); crate::perf::time(&crate::perf::SUBMIT, || send(j)) }
/// Compiles a program in the background: the game does not wait for it.
pub fn prepare(key: (u64, u64), sh: [[u64; 2]; 3]) { if let Some(m) = JOBS.get() { let _ = m.lock().unwrap().0.send(Job::Prepare(key, sh)); } }
pub fn present(o: Obj, frame: u64) { crate::perf::time(&crate::perf::PRESENT, || send(Job::Present(o, frame))) }
/// GC_SHOT=100,200 saves those frames as shot-N.png; GC_CAP=N saves frame N as cap.bin for `--replay`.
pub fn start() {
    let (tx, rx) = mpsc::channel(); let (atx, arx) = mpsc::channel(); let _ = JOBS.set(Mutex::new((tx, arx)));
    let list = |n: &str| -> Vec<u64> { std::env::var(n).unwrap_or_default().split(',').filter_map(|x| x.parse().ok()).collect() }; let (shots, caps) = (list("GC_SHOT"), list("GC_CAP")); let copies = std::env::var("GC_CAP").is_ok_and(|v| v == "copy"); // frames that copy textures
    std::thread::Builder::new().stack_size(16 << 20).spawn(move || unsafe {
        crate::sys::join();
        let mut r = match Renderer::new(Mem::Live { rec: None }) { Ok(r) => r, Err(e) => { log!("video unavailable: {e}"); return } };
        let (mut n, mut ms) = (0, 0.0);
        let mut todo: VecDeque<Todo> = VecDeque::new();
        if let Some(p) = crate::pcm::dir().map(|d| d.join("shaders.bin")) { todo.extend(unpack(&std::fs::read(&p).unwrap_or_default()).into_iter().map(Todo::Stored)); r.store = File::options().create(true).append(true).open(p).ok() }
        loop { let job = if todo.is_empty() { rx.recv_timeout(Duration::from_millis(15)) } else { rx.try_recv().map_err(|e| match e { mpsc::TryRecvError::Empty => mpsc::RecvTimeoutError::Timeout, _ => mpsc::RecvTimeoutError::Disconnected }) }; match job {
            Ok(Job::Prepare(k, sh)) => todo.push_back(Todo::Game(k, sh)),
            // Nothing to draw right now: get one program ready.
            Err(mpsc::RecvTimeoutError::Timeout) if !todo.is_empty() => { let w = todo.pop_front().unwrap(); let t = std::time::Instant::now(); r.prepare(w); n += 1; ms += t.elapsed().as_secs_f64() * 1e3; }
            Ok(Job::Run(c, b, f)) => { let cap = caps.contains(&f) || copies && c.iter().any(|c| c.op == Op::CopyTexTex); if cap { r.tex.values_mut().filter(|t| !t.target).for_each(|t| t.gen = 0); if let Mem::Live { rec } = &mut r.mem { *rec = Some(BTreeMap::new()) } r.progs.clear(); r.same.clear() }
                crate::perf::time(&crate::perf::RUN, || crate::nvn::with_tables(|t| r.run(&c, &b, t)));
                if cap { if let Mem::Live { rec } = &mut r.mem { let m = rec.take().unwrap(); if let Some(o) = crate::nvn::screen() { crate::nvn::with_tables(|t| save(&if caps.len() > 1 { format!("cap-{f}.bin") } else { "cap.bin".into() }, &c, &b, t, &m, &o)) } } } let _ = atx.send(()); }
            Ok(Job::Present(o, f)) => { if shots.contains(&f) { r.shot = Some(format!("shot-{f}.png")) } r.present(&o); let _ = atx.send(()); if n > 0 && todo.is_empty() { log!("render: {n} programs prepared in {ms:.0} ms"); n = 0; ms = 0.0 } }
            Err(mpsc::RecvTimeoutError::Timeout) => r.win.pump(), Err(_) => return } }
    }).unwrap();
}

#[cfg(test)] mod tests {
    use super::*;
    #[test] fn stored_shaders_round_trip() {
        let s = |n: usize, k: usize| Stage { data: 0, co: 0, code: (0..n).map(|i| i as u8).collect(), k: vec![7; k] }; let (a, b) = (vec![s(100, 0), s(60, 4)], vec![s(9, 1)]);
        let mut f = pack(&a); f.extend(pack(&b)); assert_eq!(unpack(&f), [a.clone(), b.clone()]); assert_eq!(unpack(&f[..f.len() - 1]), [a.clone()]); // cut short while writing
        f[20] ^= 1; assert!(unpack(&f).is_empty()); assert_ne!(digest(&a), digest(&b)); let mut m = a.clone(); m[1].k[0] = 8; assert_ne!(digest(&a), digest(&m)); m = a.clone(); m[0].data = 5; assert_eq!(digest(&a), digest(&m)) }
    #[test] fn meter_counts_and_draws() {
        let mut m = Meter::new(); m.mode = 2; let t = m.last; for i in 1..=30 { m.tick(t + Duration::from_micros(16667 * i)) } assert_eq!(m.text, "60 FPS  16.7 MS  MAX 17");
        assert_eq!(Meter::cells("1"), [[1, 0, 1], [0, 1, 2], [1, 2, 1], [1, 3, 1], [0, 4, 3]]); assert!(Meter::cells(" ").is_empty()); assert_eq!(Meter::cells("70")[0], [0, 0, 3]); assert_eq!(Meter::cells("70")[5][0], 4) }
    #[test] fn deswizzle_matches_the_formula() { for (w, h, bpp, g) in [(37, 21, 4, 1), (64, 64, 4, 3), (5, 3, 16, 0), (130, 40, 1, 2)] { let src: Vec<u8> = (0..level_size(w, h, bpp, g)).map(|i| (i * 31 + i / 251) as u8).collect(); let out = deswizzle(&src, w, h, bpp, g); let gobs = (w * bpp).div_ceil(64);
        for y in 0..h { for x in 0..w * bpp { let o = (y / (8 << g)) * gobs * (512 << g) + (x / 64) * (512 << g) + (y % (8 << g) / 8) * 512 + ((x & 32) << 3 | (y & 6) << 5 | (x & 16) << 1 | (y & 1) << 4 | x & 15); assert_eq!(out[y * w * bpp + x], src[o], "{w}x{h} {x},{y}") } } } }
}
