//! Less memory: big files the game reads once and leaves in its heap are dropped a few seconds later, as long as they still equal
//! the file on disk, and come back by themselves when touched. Works in blocks of 64 KB:
//! after a read the block is read-only (a write makes it ordinary memory again); then it is decommitted; an access faults and reloads it.
use crate::{kernel, log};
use std::{collections::VecDeque, ffi::c_void, fs::File, os::windows::{fs::FileExt, io::{AsRawHandle, FromRawHandle}}, sync::{atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst}, Mutex}, time::{Duration, Instant}};
#[link(name = "kernel32")]
extern "system" { fn VirtualProtect(a: u64, n: usize, p: u32, old: *mut u32) -> i32; fn VirtualAlloc(a: u64, n: usize, t: u32, p: u32) -> u64; fn VirtualFree(a: u64, n: usize, t: u32) -> i32; fn ReOpenFile(h: *mut c_void, access: u32, share: u32, flags: u32) -> *mut c_void;
    fn OpenThread(a: u32, i: i32, id: u32) -> usize; fn CloseHandle(h: usize) -> i32; fn GetCurrentThreadId() -> u32; fn SuspendThread(h: usize) -> u32; fn ResumeThread(h: usize) -> u32; fn GetThreadContext(h: usize, c: *mut u8) -> i32; }
const B: u64 = 64 << 10; const AHEAD: usize = 8; const AGE: Duration = Duration::from_secs(3);
/// Smallest read worth following.
pub const MIN: u64 = 128 << 10;
#[derive(Clone, Copy, PartialEq, Debug)] enum S { Plain, Clean, Gone }
#[derive(Clone, Copy)] struct Block { st: S, file: u32, off: u64, turn: u32 }
struct Src { file: Option<File>, refs: u32 }
struct State { blocks: Vec<Block>, files: Vec<Src>, queue: VecDeque<(u32, u32, Instant)>, threads: Vec<(u32, usize)>, turn: u32, buf: Vec<u8>, ctx: Ctx }
#[repr(align(16))] struct Ctx([u8; 1232]);
static L: Mutex<Option<State>> = Mutex::new(None); static BASE: AtomicU64 = AtomicU64::new(0); static SIZE: AtomicU64 = AtomicU64::new(0);
static BACK: AtomicUsize = AtomicUsize::new(0); static GONE: AtomicUsize = AtomicUsize::new(0); static PEEK: AtomicUsize = AtomicUsize::new(0); static WORST: AtomicU64 = AtomicU64::new(0);

/// The game's heap exists from here on. GC_LAZY=0 turns everything off.
pub fn start(base: u64, size: u64) {
    if BASE.load(SeqCst) != 0 || size == 0 || std::env::var("GC_LAZY").as_deref() == Ok("0") { return }
    let mut g = L.lock().unwrap(); let s = g.get_or_insert_with(new); s.blocks = vec![Block { st: S::Plain, file: 0, off: 0, turn: 0 }; (size / B) as usize]; drop(g);
    SIZE.store(size / B * B, SeqCst); BASE.store(base, SeqCst);
    std::thread::spawn(|| loop { std::thread::sleep(Duration::from_millis(20)); for _ in 0..32 { if !unsafe { drop_one() } { break } } });
}
fn new() -> State { State { blocks: vec![], files: vec![], queue: VecDeque::new(), threads: vec![], turn: 0, buf: vec![0; B as usize * AHEAD], ctx: Ctx([0; 1232]) } }
/// Every thread that touches the game's memory calls this first: they are paused while a block is put back.
pub fn join() {
    struct Leave(u32); impl Drop for Leave { fn drop(&mut self) { if let Some(s) = L.lock().unwrap().as_mut() { s.threads.retain(|t| { if t.0 == self.0 { unsafe { CloseHandle(t.1); } } t.0 != self.0 }) } } }
    thread_local! { static ME: Leave = { let id = unsafe { GetCurrentThreadId() }; let h = unsafe { OpenThread(0x1FFFFF, 0, id) }; L.lock().unwrap().get_or_insert_with(new).threads.push((id, h)); Leave(id) }; }
    ME.with(|_| ());
}
fn on() -> bool { BASE.load(SeqCst) != 0 }
/// Whole blocks inside [a, a + n), as indexes.
fn inside(base: u64, size: u64, a: u64, n: u64) -> std::ops::Range<usize> { if a < base || a + n > base + size { return 0..0 } let (f, l) = ((a - base).div_ceil(B), (a + n - base) / B); f as usize..l.max(f) as usize }
/// Blocks touching [a, a + n).
fn around(base: u64, size: u64, a: u64, n: u64) -> std::ops::Range<usize> { let (s, e) = (a.max(base), (a + n).min(base + size)); if s >= e { return 0..0 } ((s - base) / B) as usize..(e - base).div_ceil(B) as usize }
impl State {
    fn unref(&mut self, f: u32) { let s = &mut self.files[f as usize]; s.refs -= 1; if s.refs == 0 { s.file = None } }
    fn add(&mut self, f: File) -> u32 { let s = Src { file: Some(f), refs: 1 }; match self.files.iter().position(|x| x.refs == 0) { Some(i) => { self.files[i] = s; i as u32 } None => { self.files.push(s); self.files.len() as u32 - 1 } } }
    /// Block `i` now holds exactly the file's bytes at `off`.
    unsafe fn follow(&mut self, i: usize, file: u32, off: u64) {
        if self.blocks[i].st != S::Plain { return } let mut o = 0; if VirtualProtect(BASE.load(SeqCst) + i as u64 * B, B as usize, 2, &mut o) == 0 { return }
        self.turn += 1; self.files[file as usize].refs += 1; self.blocks[i] = Block { st: S::Clean, file, off, turn: self.turn }; self.queue.push_back((i as u32, self.turn, Instant::now()));
    }
    unsafe fn plain(&mut self, i: usize) { let mut o = 0; VirtualProtect(BASE.load(SeqCst) + i as u64 * B, B as usize, 4, &mut o); self.blocks[i].st = S::Plain; self.unref(self.blocks[i].file) }
    /// Brings back block `i` and the ones after it that follow it in the same file. The others must never see half-filled memory, so they are paused meanwhile;
    /// nothing here may allocate then: a paused thread may own the allocator's lock.
    unsafe fn restore(&mut self, i: usize) {
        let t = Instant::now(); let b = self.blocks[i]; let mut n = 1; while n < AHEAD && self.blocks.get(i + n).is_some_and(|x| x.st == S::Gone && x.file == b.file && x.off == b.off + n as u64 * B) { n += 1 }
        let len = n * B as usize; let mut k = 0; while k < len { match self.files[b.file as usize].file.as_ref().map(|f| f.seek_read(&mut self.buf[k..len], b.off + k as u64)) { Some(Ok(r)) if r > 0 => k += r, e => { eprintln!("error: could not read a game file again ({e:?})"); std::process::exit(8) } } }
        let me = GetCurrentThreadId(); let at = BASE.load(SeqCst) + i as u64 * B;
        for x in &self.threads { if x.0 != me { SuspendThread(x.1); *(self.ctx.0.as_mut_ptr().add(0x30) as *mut u32) = 0x100001; GetThreadContext(x.1, self.ctx.0.as_mut_ptr()); } } // reading the context waits for the pause
        let ok = VirtualAlloc(at, len, 0x1000, 4) == at; if ok { std::ptr::copy_nonoverlapping(self.buf.as_ptr(), at as *mut u8, len) }
        for x in &self.threads { if x.0 != me { ResumeThread(x.1); } }
        if !ok { eprintln!("error: out of memory"); std::process::exit(8) }
        for j in i..i + n { self.blocks[j].st = S::Plain; self.unref(b.file) } BACK.fetch_add(n, SeqCst); WORST.fetch_max(t.elapsed().as_micros() as u64, SeqCst);
    }
    /// File position of 64 KB at `a`, if they are known to equal a file.
    fn origin(&self, base: u64, size: u64, a: u64) -> Option<(u32, u64)> {
        let r = around(base, size, a, B); let x = self.blocks.get(r.start)?; if a < base || a + B > base + size || x.st == S::Plain { return None }
        if r.len() == 2 { let y = &self.blocks[r.start + 1]; if y.st == S::Plain || y.file != x.file || y.off != x.off + B { return None } } Some((x.file, x.off + (a - base) % B))
    }
}
/// Drops the oldest block that is due; false when there is none.
unsafe fn drop_one() -> bool {
    let mut g = L.lock().unwrap(); let Some(s) = g.as_mut() else { return false }; let Some(&(i, turn, t)) = s.queue.front() else { return false }; if t.elapsed() < AGE { return false } s.queue.pop_front(); let b = &mut s.blocks[i as usize];
    if b.st == S::Clean && b.turn == turn && VirtualFree(BASE.load(SeqCst) + i as u64 * B, B as usize, 0x4000) != 0 { b.st = S::Gone; GONE.fetch_add(1, SeqCst); } true
}
/// An access violation at `a`: true if it was ours and the instruction can run again.
pub unsafe fn fault(a: u64, write: bool) -> bool {
    let base = BASE.load(SeqCst); if base == 0 || a < base || a >= base + SIZE.load(SeqCst) { return false } let i = ((a - base) / B) as usize;
    let mut g = L.lock().unwrap(); let s = g.as_mut().unwrap(); match s.blocks[i].st { S::Gone => s.restore(i), S::Clean if write => s.plain(i), _ => {} } true // otherwise another thread has just fixed it
}
/// Copies [a, a + n) to `out` without bringing dropped blocks back: those are read straight from their file. False, and nothing done, if none is missing.
/// For textures: once on the card, the game's copy is not needed again.
pub unsafe fn peek(a: u64, n: usize, out: &mut Vec<u8>) -> bool {
    if !on() { return false } let (base, size) = (BASE.load(SeqCst), SIZE.load(SeqCst)); let g = L.lock().unwrap(); let s = g.as_ref().unwrap(); let r = around(base, size, a, n as u64);
    if a < base || a + n as u64 > base + size || !s.blocks[r.clone()].iter().any(|b| b.st == S::Gone) { return false } if out.len() < n { out.resize(n, 0) }
    let mut i = r.start; while i < r.end { let b = s.blocks[i]; let mut j = i + 1; while j < r.end && { let x = &s.blocks[j]; (x.st == S::Gone) == (b.st == S::Gone) && (b.st != S::Gone || x.file == b.file && x.off == b.off + (j - i) as u64 * B) } { j += 1 }
        let from = (base + i as u64 * B).max(a); let to = (base + j as u64 * B).min(a + n as u64); let d = &mut out[(from - a) as usize..(to - a) as usize];
        if b.st == S::Gone { if s.files[b.file as usize].file.as_ref().unwrap().seek_read(d, b.off + (from - base - i as u64 * B)).ok() != Some(d.len()) { return false } } else { std::ptr::copy_nonoverlapping(from as *const u8, d.as_mut_ptr(), d.len()) } i = j }
    PEEK.fetch_add(n, SeqCst); true
}
/// Before Windows itself reads or writes here: it reports an error instead of faulting.
pub unsafe fn settle(a: u64, n: u64) { if !on() || n == 0 { return } let mut g = L.lock().unwrap(); let s = g.as_mut().unwrap(); for i in around(BASE.load(SeqCst), SIZE.load(SeqCst), a, n) { if s.blocks[i].st == S::Gone { s.restore(i) } if s.blocks[i].st == S::Clean { s.plain(i) } } }
/// [a, a + n) was just filled with the bytes at `off` of a file that never changes.
pub unsafe fn from_file(a: u64, n: u64, f: &File, off: u64) {
    if !on() || n < MIN { return } let (base, size) = (BASE.load(SeqCst), SIZE.load(SeqCst)); let r = inside(base, size, a, n); if r.is_empty() { return }
    let h = ReOpenFile(f.as_raw_handle() as _, 0x8000_0000, 7, 0); if h as isize == -1 { return } // a handle of its own: the position is not shared
    let f = File::from_raw_handle(h as _); let mut g = L.lock().unwrap(); let s = g.as_mut().unwrap(); let id = s.add(f); for i in r { s.follow(i, id, off + (base + i as u64 * B - a)) } s.unref(id)
}
/// memcpy; what is copied from an untouched file is known to equal that file too.
pub unsafe fn copy(d: u64, src: u64, n: u64) {
    let mut v = vec![]; let (base, size) = (BASE.load(SeqCst), SIZE.load(SeqCst));
    if on() && n >= MIN && (d + n <= src || src + n <= d) { let mut g = L.lock().unwrap(); let s = g.as_mut().unwrap(); for i in inside(base, size, d, n) { if let Some((f, o)) = s.origin(base, size, src + (base + i as u64 * B - d)) { s.files[f as usize].refs += 1; v.push((i, f, o)) } } }
    std::ptr::copy(src as *const u8, d as *mut u8, n as usize);
    if !v.is_empty() { let mut g = L.lock().unwrap(); let s = g.as_mut().unwrap(); for (i, f, o) in v { s.follow(i, f, o); s.unref(f) } }
}
pub fn summary() { if on() { let m = |x: &AtomicUsize| x.load(SeqCst) / 16; log!("memory: {} MB of files released, {} MB reloaded (worst wait {:.1} ms), {} MB of textures read directly", m(&GONE), m(&BACK), WORST.load(SeqCst) as f64 / 1e3, PEEK.load(SeqCst) >> 20) } let _ = kernel::uptime; }

#[cfg(test)] mod tests {
    use super::*;
    #[test] fn block_ranges() { let b = 0x10_0000; assert_eq!(inside(b, 8 * B, b + 1, 3 * B), 1..3); assert_eq!(inside(b, 8 * B, b, B), 0..1); assert!(inside(b, 8 * B, b + 1, B).is_empty()); assert!(inside(b, 8 * B, b - B, 3 * B).is_empty()); assert_eq!(around(b, 8 * B, b + 1, B), 0..2); assert_eq!(around(b, 8 * B, b + 7 * B, 9 * B), 7..8); assert!(around(b, 8 * B, b + 9 * B, B).is_empty()) }
    unsafe extern "system" fn handler(e: *mut crate::win::ExcPtrs) -> i32 { let r = &*(*e).rec; if r.code == 0xC0000005 && fault(r.info[1], r.info[0] == 1) { -1 } else { 0 } }
    /// Real memory, real faults: drop, reload, write, copy, with several threads reading at once.
    #[test] fn dropped_memory_comes_back_whole() { unsafe {
        let n = 40 * B; let d: Vec<u8> = (0..n + 100).map(|i| (i * 7 + i / 253) as u8).collect(); let p = std::env::temp_dir().join(format!("gc-lazy-{}.bin", std::process::id())); std::fs::write(&p, &d).unwrap(); let f = File::open(&p).unwrap();
        let base = VirtualAlloc(0, 256 * B as usize, 0x3000, 4); crate::win::AddVectoredExceptionHandler(1, handler); start(base, 256 * B); assert!(on()); join();
        let (a, c) = (base + 100, base + 100 * B + 5000); let view = |a: u64| std::slice::from_raw_parts(a as *const u8, n as usize);
        std::ptr::copy_nonoverlapping(d[100..].as_ptr(), a as *mut u8, n as usize); from_file(a, n, &f, 100); copy(c, a, n);
        let gone = |r: std::ops::Range<usize>| L.lock().unwrap().as_ref().unwrap().blocks[r].iter().filter(|b| b.st == S::Gone).count();
        let t = Instant::now(); while gone(0..256) < 77 && t.elapsed().as_secs() < 20 { std::thread::sleep(Duration::from_millis(50)) } assert_eq!((gone(0..60), gone(100..160)), (39, 38)); // the copy's first block starts in one that is only partly the file's
        let mut o = vec![]; for (x, k) in [(777, 20 * B as usize + 5), (0, n as usize), (B as usize * 38, 2 * B as usize)] { assert!(peek(a + x as u64, k, &mut o)); assert!(o[..k] == d[100 + x..100 + x + k]); assert!(peek(c + x as u64, k, &mut o)); assert!(o[..k] == d[100 + x..100 + x + k]) } assert_eq!(gone(0..256), 77); assert!(!peek(a, 50, &mut o));
        *((a + 5 * B) as *mut u8) ^= 0xff; assert_eq!(*((a + 5 * B) as *const u8), d[100 + 5 * B as usize] ^ 0xff); *((a + 5 * B) as *mut u8) ^= 0xff; // a write reloads first
        let bad: usize = std::thread::scope(|s| (0..6).map(|_| s.spawn(|| { join(); (0..n as usize / 64).filter(|i| { let i = i * 64; view(c)[i] != d[100 + i] || view(a)[i] != d[100 + i] }).count() })).collect::<Vec<_>>().into_iter().map(|h| h.join().unwrap()).sum()); assert_eq!(bad, 0);
        assert!(view(a) == &d[100..100 + n as usize] && view(c) == &d[100..100 + n as usize]); assert_eq!(gone(0..256), 0); assert!(L.lock().unwrap().as_ref().unwrap().files.iter().all(|f| f.refs == 0 && f.file.is_none()));
        // read-only stage: a write is kept and the block is no longer dropped; `settle` makes it writable for Windows
        from_file(a, n, &f, 100); *((a + 3 * B) as *mut u8) = 1; settle(a + 10 * B, 1); std::thread::sleep(AGE + Duration::from_secs(1)); assert_eq!(gone(0..60), 37); assert_eq!(*((a + 3 * B) as *const u8), 1); settle(a, n); assert_eq!(gone(0..60), 0); assert!(view(a)[4 * B as usize..] == d[100 + 4 * B as usize..100 + n as usize]);
        drop(f); let _ = std::fs::remove_file(p);
    } }
}
