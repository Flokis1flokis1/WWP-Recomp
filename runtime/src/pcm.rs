//! Loading time: the game decodes hundreds of Opus sounds to PCM on every start. The result is kept in <project>/cache.
use crate::{kernel, lazy, log, nvn, world};
use a64::Ctx;
use std::{fs, path::PathBuf, sync::{atomic::{AtomicU32, Ordering::Relaxed}, OnceLock}};

fn main_base() -> u64 { world().mods[1].base }
/// The game joins the decoded pieces with memcpy(dst, piece, bytes *left*): every call but the last also drags along
/// megabytes that the next call overwrites. Copying just the piece (list node in x24, its size at +0x18) gives the same buffer.
const JOIN: u64 = 0x1f2fc;
pub unsafe fn memcpy(c: &mut Ctx) {
    let mut n = c.x[2]; if c.x[30] == main_base() + JOIN { n = n.min(*((c.x[24] + 0x18) as *const u64)) }
    lazy::copy(c.x[0], c.x[1], n);
}

fn hash(d: &[u8], ch: u32) -> u128 { // two independent 64-bit mixes
    let (mut a, mut b) = (0xcbf2_9ce4_8422_2325u64 ^ ch as u64, 0x9e37_79b9_7f4a_7c15u64 ^ d.len() as u64);
    for c in d.chunks(8) { let mut w = [0; 8]; w[..c.len()].copy_from_slice(c); let w = u64::from_le_bytes(w);
        a = (a ^ w).wrapping_mul(0x0000_0100_0000_01b3).rotate_left(29); b = (b.rotate_left(23) ^ w).wrapping_mul(0xff51_afd7_ed55_8ccd); b ^= b >> 32 }
    (a as u128) << 64 | b as u128
}
/// None when the cache is off (GC_CACHE=0) or the folder cannot be created.
pub fn dir() -> Option<&'static PathBuf> {
    static D: OnceLock<Option<PathBuf>> = OnceLock::new();
    D.get_or_init(|| { if std::env::var("GC_CACHE").as_deref() == Ok("0") { return None } let d = crate::home().join("cache"); fs::create_dir_all(&d).ok()?; Some(d) }).as_ref()
}
/// Sounds from this size on are music: they may leave memory while not playing. Short effects stay, they must start at once.
const MUSIC: usize = 1 << 20;
const VOICE: u64 = 256 << 10;
/// Whether the cache may still grow: checked once per session, 1 GB at most.
fn room() -> bool { static FULL: OnceLock<bool> = OnceLock::new(); !*FULL.get_or_init(|| dir().and_then(|d| fs::read_dir(d).ok()).is_some_and(|d| d.flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum::<u64>() > 1 << 30)) }
const MAGIC: u32 = 0x314d_4350; // "PCM1"
/// File: magic, samples, byte count, 0, PCM.
fn parse(f: &[u8]) -> Option<(u32, &[u8])> {
    let w = |i: usize| Some(u32::from_le_bytes(f.get(4 * i..4 * i + 4)?.try_into().unwrap()));
    let d = f.get(16..)?; (w(0)? == MAGIC && w(2)? as usize == d.len()).then_some((w(1)?, d))
}
fn pack(samples: u32, d: &[u8]) -> Vec<u8> { let mut o = Vec::with_capacity(16 + d.len()); for w in [MAGIC, samples, d.len() as u32, 0] { o.extend(w.to_le_bytes()) } o.extend(d); o }

/// main+0x1f050(this, &bytes, &samples, opus, len, .., channels, decoder, work, work size) -> PCM allocated from the heap at this+0x3e8.
pub unsafe fn decode(c: &mut Ctx) {
    static N: AtomicU32 = AtomicU32::new(0);
    let (this, bytes, samples, src, len) = (c.x[0], c.x[1], c.x[2], c.x[3], c.x[4]);
    // Everything loaded up to the opening screens, then only voice lines (each one froze the picture for 15-40 ms): songs would fill the disk.
    let file = if len == 0 || nvn::frames() > 600 && len > VOICE { None } else { dir().map(|d| d.join(format!("{:032x}.pcm", hash(std::slice::from_raw_parts(src as *const u8, len as usize), c.x[6] as u32)))) };
    if let Some(f) = file.as_ref().and_then(|f| fs::read(f).ok()) { if let Some((n, d)) = parse(&f) { crate::ahead::used(file.as_ref().unwrap());
        let p = crate::sdk(c, "_ZN2nn4lmem19AllocateFromExpHeapEPNS0_6detail8HeapHeadEmi", &[*((this + 0x3e8) as *const u64), d.len() as u64, 64]);
        if p != 0 {
            std::ptr::copy_nonoverlapping(d.as_ptr(), p as *mut u8, d.len());
            if d.len() >= MUSIC { if let Some(f) = file.as_ref().and_then(|f| fs::File::open(f).ok()) { lazy::from_file(p, d.len() as u64, &f, 16) } }
            *(bytes as *mut u32) = d.len() as u32; *(samples as *mut u32) = n; c.x[0] = p; return
        }
    } }
    original(c);
    if let Some(f) = file.filter(|_| room()) {
        let d = std::slice::from_raw_parts(c.x[0] as *const u8, *(bytes as *const u32) as usize); let id = N.fetch_add(1, Relaxed);
        if id == 0 { log!("sound: keeping the decoded sounds in {}; the next start will be faster", f.parent().unwrap().display()) }
        lazy::settle(c.x[0], d.len() as u64); let t = f.with_extension(format!("{}-{id}.tmp", std::process::id())); // renamed when complete: never a half-written entry
        if fs::write(&t, pack(*(samples as *const u32), d)).and_then(|_| fs::rename(&t, &f)).is_err() { let _ = fs::remove_file(&t); }
    }
}
/// The hook sits on the function's first instruction (sub sp, sp, #0xc0): do that and enter at the second.
unsafe fn original(c: &mut Ctx) { let _ = kernel::uptime; c.sp -= 0xc0; crate::call(c, main_base() + 0x1f054) }

#[cfg(test)] mod tests {
    use super::*;
    #[test] fn entry_round_trip() { let f = pack(7, &[1, 2, 3]); assert_eq!(parse(&f), Some((7, &[1u8, 2, 3][..]))); assert_eq!(parse(&f[..18]), None); assert_eq!(parse(&f[..5]), None) }
    #[test] fn hash_sees_every_input() { let h = hash(b"abcdefghij", 2); assert_ne!(h, hash(b"abcdefghij", 1)); assert_ne!(h, hash(b"abcdefghi", 2)); assert_ne!(h, hash(b"abcdefghij\0", 2)); assert_ne!(h, hash(b"bbcdefghij", 2)) }
}
