//! What the runtime needs from Windows: memory, faults, threads, files and time. `sys_linux.rs` offers the same functions.
#![allow(non_snake_case)]
use std::{ffi::c_void, fs::File, io, os::windows::{fs::{FileExt, OpenOptionsExt}, io::{AsRawHandle, FromRawHandle}}, path::Path, sync::{atomic::{AtomicUsize, Ordering::SeqCst}, Mutex}};
#[repr(C)] struct ExcRecord { code: u32, flags: u32, next: usize, addr: u64, n: u32, info: [u64; 15] }
#[repr(C)] struct ExcPtrs { rec: *mut ExcRecord, ctx: *mut u8 }
#[link(name = "kernel32")] extern "system" {
    fn VirtualAlloc(a: u64, s: usize, t: u32, p: u32) -> u64; fn VirtualFree(a: u64, s: usize, t: u32) -> i32; fn VirtualProtect(a: u64, n: usize, p: u32, old: *mut u32) -> i32;
    fn AddVectoredExceptionHandler(first: u32, h: unsafe extern "system" fn(*mut ExcPtrs) -> i32) -> usize; fn ExitThread(c: u32) -> !;
    fn CreateFileMappingW(f: isize, s: usize, p: u32, hi: u32, lo: u32, n: usize) -> usize; fn MapViewOfFile(m: usize, a: u32, hi: u32, lo: u32, n: usize) -> u64; fn ReOpenFile(h: *mut c_void, access: u32, share: u32, flags: u32) -> *mut c_void;
    fn AttachConsole(p: u32) -> i32; fn AllocConsole() -> i32; fn GetStdHandle(n: u32) -> usize;
    fn OpenThread(a: u32, i: i32, id: u32) -> usize; fn CloseHandle(h: usize) -> i32; fn GetCurrentThreadId() -> u32; fn SuspendThread(h: usize) -> u32; fn ResumeThread(h: usize) -> u32; fn GetThreadContext(h: usize, c: *mut u8) -> i32;
    fn FileTimeToSystemTime(f: *const u64, s: *mut SysTime) -> i32; fn SystemTimeToFileTime(s: *const SysTime, f: *mut u64) -> i32; fn SystemTimeToTzSpecificLocalTime(z: *const u8, u: *const SysTime, l: *mut SysTime) -> i32;
}
/// For the texts of the launcher.
pub const NAME: &str = "Windows";
const RESERVE: u32 = 0x2000; const COMMIT: u32 = 0x1000; const RW: u32 = 4;

// ---- memory
/// Takes the addresses [a, a + n), without memory behind them yet.
pub fn reserve(a: u64, n: u64) -> bool { unsafe { VirtualAlloc(a, n as usize, RESERVE, RW) == a } }
/// The same for the game's heap, whose blocks `lazy` drops and brings back. `a` = 0: anywhere. Returns the address, or 0.
pub fn reserve_heap(a: u64, n: u64) -> u64 { unsafe { VirtualAlloc(a, n as usize, RESERVE, RW) } }
/// Memory for part of what was reserved; keeps what is already there.
pub fn commit(a: u64, n: u64) -> bool { n == 0 || unsafe { VirtualAlloc(a, n as usize, COMMIT, RW) != 0 } }
pub fn decommit(a: u64, n: u64) { unsafe { VirtualFree(a, n as usize, 0x4000); } }
/// Zeroed memory at any address, or 0.
pub fn alloc(n: u64) -> u64 { unsafe { VirtualAlloc(0, n as usize, RESERVE | COMMIT, RW) } }

/// Heap blocks: read-only, or ordinary again.
pub fn heap_protect(a: u64, n: u64, write: bool) -> bool { let mut o = 0; unsafe { VirtualProtect(a, n as usize, if write { 4 } else { 2 }, &mut o) != 0 } }
/// Gives a block's memory back; touching it faults from then on.
pub fn heap_drop(a: u64, n: u64) -> bool { unsafe { VirtualFree(a, n as usize, 0x4000) != 0 } }
/// Dropped memory comes back with these bytes. Other threads must never see it half filled, so they are paused meanwhile;
/// nothing here may allocate then: a paused thread may own the allocator's lock.
pub unsafe fn heap_fill(a: u64, b: &[u8]) -> bool {
    let mut g = THREADS.lock().unwrap(); let t = &mut *g; let me = GetCurrentThreadId();
    for x in &t.0 { if x.0 != me { SuspendThread(x.1); *(t.1 .0.as_mut_ptr().add(0x30) as *mut u32) = 0x100001; GetThreadContext(x.1, t.1 .0.as_mut_ptr()); } } // reading the context waits for the pause
    let ok = VirtualAlloc(a, b.len(), COMMIT, RW) == a; if ok { std::ptr::copy_nonoverlapping(b.as_ptr(), a as *mut u8, b.len()) }
    for x in &t.0 { if x.0 != me { ResumeThread(x.1); } } ok
}
#[repr(align(16))] struct Ctx([u8; 1232]);
static THREADS: Mutex<(Vec<(u32, usize)>, Ctx)> = Mutex::new((vec![], Ctx([0; 1232])));
/// Every thread that touches the game's memory calls this first, for `heap_fill`.
pub fn join() {
    struct Leave(u32); impl Drop for Leave { fn drop(&mut self) { THREADS.lock().unwrap().0.retain(|t| { if t.0 == self.0 { unsafe { CloseHandle(t.1); } } t.0 != self.0 }) } }
    thread_local! { static ME: Leave = { let id = unsafe { GetCurrentThreadId() }; let h = unsafe { OpenThread(0x1FFFFF, 0, id) }; THREADS.lock().unwrap().0.push((id, h)); Leave(id) }; }
    ME.with(|_| ());
}

// ---- faults and threads
#[derive(Clone, Copy, PartialEq, Debug)] pub enum Kind { Read(u64), Write(u64), Execute(u64), Other(u32) }
/// `rbx` holds the CPU state while translated code runs.
pub struct Fault { pub kind: Kind, pub pc: u64, pub rbx: u64 }
static HANDLER: AtomicUsize = AtomicUsize::new(0);
/// `f` returns true when it has solved the fault and the instruction can run again.
pub fn on_fault(f: fn(&Fault) -> bool) { if HANDLER.swap(f as *const () as usize, SeqCst) == 0 { unsafe { AddVectoredExceptionHandler(1, handler); } } }
unsafe extern "system" fn handler(e: *mut ExcPtrs) -> i32 {
    let r = &*(*e).rec; let kind = match (r.code, r.info[0]) { (0xC0000005, 0) => Kind::Read(r.info[1]), (0xC0000005, 1) => Kind::Write(r.info[1]), (0xC0000005, _) => Kind::Execute(r.info[1]), (c @ (0xC000001D | 0xC0000094), _) => Kind::Other(c), _ => return 0 };
    let f: fn(&Fault) -> bool = std::mem::transmute(HANDLER.load(SeqCst)); if f(&Fault { kind, pc: r.addr, rbx: *((*e).ctx.add(0x90) as *const u64) }) { -1 } else { 0 }
}
/// Runs a guest thread; `exit_thread` may end it from any depth.
pub fn guest_thread(f: impl FnOnce()) { f() }
pub fn exit_thread() -> ! { unsafe { ExitThread(0) } }
/// Ends the program.
pub fn quit(code: i32) -> ! { std::process::exit(code) }

// ---- files
/// Maps a file of machine code, read-only and executable. Its pages are shared with the disk cache, like those of a program.
pub fn map_code(p: &Path) -> Option<(u64, u64)> {
    let f = File::open(p).ok()?; let n = f.metadata().ok()?.len();
    // The mapping needs execute access to the file, which File::open does not ask for.
    let f = File::options().access_mode(0xA000_0000).open(p).ok().unwrap_or(f);
    unsafe { let m = CreateFileMappingW(f.as_raw_handle() as isize, 0, 0x20, 0, 0, 0); if m == 0 { return None } let a = MapViewOfFile(m, 0x24, 0, 0, 0); (a != 0).then_some((a, n)) }
}
pub fn read_at(f: &File, b: &mut [u8], off: u64) -> io::Result<usize> { f.seek_read(b, off) }
/// A handle for `read_at` that does not disturb the position of `f`.
pub fn reopen(f: &File) -> Option<File> { unsafe { let h = ReOpenFile(f.as_raw_handle() as _, 0x8000_0000, 7, 0); (h as isize != -1).then(|| File::from_raw_handle(h as _)) } }
/// This is a window program; its text modes borrow the terminal that started them, or open one.
pub fn console() { unsafe { if matches!(GetStdHandle(-11i32 as u32), 0 | usize::MAX) && AttachConsole(u32::MAX) == 0 { AllocConsole(); } } }
/// The launcher recognizes a running game by its window.
pub fn mark_game() {}

// ---- time
/// Year, month, weekday (0 = Sunday), day, hour, minute, second, ms.
pub type SysTime = [u16; 8];
const UNIX: u64 = 11_644_473_600; // seconds from 1601 to 1970
pub fn utc(t: i64) -> SysTime { let f = (t.max(0) as u64).min(1 << 35).wrapping_add(UNIX) * 10_000_000; let mut s = [0; 8]; unsafe { FileTimeToSystemTime(&f, &mut s) }; s }
pub fn unix(s: &SysTime) -> i64 { let mut f = 0; unsafe { SystemTimeToFileTime(s, &mut f) }; (f / 10_000_000) as i64 - UNIX as i64 }
pub fn local(t: i64) -> SysTime { let u = utc(t); let mut l = u; unsafe { SystemTimeToTzSpecificLocalTime(std::ptr::null(), &u, &mut l) }; l }
