//! What the runtime needs from Linux: memory, faults, threads, files, time and libraries. `sys_win.rs` offers the same functions.
use std::{ffi::{c_char, c_int, c_void, CString}, fs::File, io, os::{fd::{AsRawFd, FromRawFd}, unix::fs::FileExt}, path::{Path, PathBuf}, sync::{atomic::{AtomicI32, AtomicU64, AtomicUsize, Ordering::SeqCst}, Mutex}};
extern "C" {
    fn mmap(a: u64, n: usize, prot: c_int, flags: c_int, fd: c_int, off: i64) -> u64; fn munmap(a: u64, n: usize) -> c_int; fn mprotect(a: u64, n: usize, prot: c_int) -> c_int; fn madvise(a: u64, n: usize, how: c_int) -> c_int;
    fn memfd_create(n: *const c_char, f: u32) -> c_int; fn fallocate(fd: c_int, mode: c_int, off: i64, n: i64) -> c_int; fn pwrite(fd: c_int, b: *const u8, n: usize, off: i64) -> isize;
    fn sigaction(s: c_int, new: *const SigAction, old: *mut SigAction) -> c_int; fn __errno_location() -> *mut c_int; fn _exit(c: c_int) -> !;
    fn gmtime_r(t: *const i64, o: *mut Tm) -> *mut Tm; fn localtime_r(t: *const i64, o: *mut Tm) -> *mut Tm; fn timegm(t: *mut Tm) -> i64; fn tzset();
    fn dlopen(n: *const c_char, f: c_int) -> *mut c_void; fn dlsym(h: *mut c_void, n: *const c_char) -> *mut c_void; fn getuid() -> u32;
}
/// For the texts of the launcher.
pub const NAME: &str = "Linux";
const NONE: c_int = 0; const R: c_int = 1; const RW: c_int = 3; const RX: c_int = 5;
const SHARED: c_int = 1; const PRIVATE: c_int = 2; const ANON: c_int = 0x20; const NORESERVE: c_int = 0x4000; const NOREPLACE: c_int = 0x10_0000;
const FAILED: u64 = u64::MAX;

// ---- memory
/// The 4 KB pages that hold [a, a + n).
fn pages(a: u64, n: u64) -> (u64, usize) { let s = a & !0xfff; (s, ((a + n).next_multiple_of(0x1000) - s) as usize) }
/// Kernels that do not know NOREPLACE take the address as a hint and may answer with another.
unsafe fn place(a: u64, n: u64, flags: c_int, fd: c_int) -> u64 { let r = mmap(a, n as usize, NONE, flags | NORESERVE | if a != 0 { NOREPLACE } else { 0 }, fd, 0); if r == FAILED { return 0 } if a != 0 && r != a { munmap(r, n as usize); return 0 } r }
/// Takes the addresses [a, a + n), without memory behind them yet.
pub fn reserve(a: u64, n: u64) -> bool { unsafe { place(a, n, PRIVATE | ANON, -1) == a } }
/// Memory for part of what was reserved; keeps what is already there.
pub fn commit(a: u64, n: u64) -> bool { let (s, k) = pages(a, n); n == 0 || unsafe { mprotect(s, k, RW) == 0 } }
pub fn decommit(a: u64, n: u64) { let (s, k) = pages(a, n); unsafe { mprotect(s, k, NONE); madvise(s, k, 4); } }
/// Zeroed memory at any address, or 0.
pub fn alloc(n: u64) -> u64 { unsafe { let r = mmap(0, n as usize, RW, PRIVATE | ANON | NORESERVE, -1, 0); if r == FAILED { 0 } else { r } } }

/// The heap is a file that exists only in memory. So a dropped block can be filled through the file while its addresses still fault,
/// and appears complete: no other thread has to stop.
static HEAP: (AtomicU64, AtomicI32) = (AtomicU64::new(0), AtomicI32::new(-1));
/// Like `reserve`, for the game's heap, whose blocks `lazy` drops and brings back. `a` = 0: anywhere. Returns the address, or 0.
pub fn reserve_heap(a: u64, n: u64) -> u64 { unsafe {
    let fd = memfd_create(c"game".as_ptr(), 1); if fd < 0 { return 0 } let f = File::from_raw_fd(fd); if f.set_len(n).is_err() { return 0 }
    let r = place(a, n, SHARED, fd); if r != 0 { std::mem::forget(f); HEAP.0.store(r, SeqCst); HEAP.1.store(fd, SeqCst) } r
} }
/// Heap blocks: read-only, or ordinary again.
pub fn heap_protect(a: u64, n: u64, write: bool) -> bool { unsafe { mprotect(a, n as usize, if write { RW } else { R }) == 0 } }
/// Gives a block's memory back; touching it faults from then on.
pub fn heap_drop(a: u64, n: u64) -> bool { unsafe { mprotect(a, n as usize, NONE) == 0 && { fallocate(HEAP.1.load(SeqCst), 3 /* punch hole, keep size */, (a - HEAP.0.load(SeqCst)) as i64, n as i64); true } } }
/// Dropped memory comes back with these bytes.
pub unsafe fn heap_fill(a: u64, b: &[u8]) -> bool {
    let (fd, at) = (HEAP.1.load(SeqCst), (a - HEAP.0.load(SeqCst)) as i64); let mut k = 0;
    while k < b.len() { let r = pwrite(fd, b.as_ptr().add(k), b.len() - k, at + k as i64); if r > 0 { k += r as usize } else if r == 0 || *__errno_location() != 4 { return false } } mprotect(a, b.len(), RW) == 0
}
pub fn join() {}

// ---- faults and threads
#[derive(Clone, Copy, PartialEq, Debug)] pub enum Kind { Read(u64), Write(u64), Execute(u64), Other(u32) }
/// `rbx` holds the CPU state while translated code runs.
pub struct Fault { pub kind: Kind, pub pc: u64, pub rbx: u64 }
#[repr(C)] struct SigAction { f: usize, mask: [u64; 16], flags: c_int, restorer: usize }
static HANDLER: AtomicUsize = AtomicUsize::new(0);
/// `f` returns true when it has solved the fault and the instruction can run again.
pub fn on_fault(f: fn(&Fault) -> bool) { if HANDLER.swap(f as *const () as usize, SeqCst) == 0 {
    for s in [4, 7, 8, 11] { let a = SigAction { f: handler as *const () as usize, mask: [0; 16], flags: 0x4000_0004 /* SA_NODEFER | SA_SIGINFO */, restorer: 0 }; unsafe { sigaction(s, &a, std::ptr::null_mut()); } } } }
unsafe extern "C" fn handler(sig: c_int, info: *const u8, uc: *const u8) {
    let errno = *__errno_location(); let reg = |i: usize| *(uc.add(40 + 8 * i) as *const u64); let at = *(info.add(16) as *const u64);
    let kind = if sig == 11 || sig == 7 { let e = reg(19); if e & 16 != 0 { Kind::Execute(at) } else if e & 2 != 0 { Kind::Write(at) } else { Kind::Read(at) } } else { Kind::Other(sig as u32) };
    let f: fn(&Fault) -> bool = std::mem::transmute(HANDLER.load(SeqCst));
    if !f(&Fault { kind, pc: reg(16), rbx: reg(11) }) { let d = SigAction { f: 0, mask: [0; 16], flags: 0, restorer: 0 }; sigaction(sig, &d, std::ptr::null_mut()); } // happens again, and ends the program
    *__errno_location() = errno;
}
// A guest thread ends from inside nested translated code, which has no unwind tables: neither pthread_exit nor a panic can leave it.
// So the stack position is kept at the start and put back at the end.
std::arch::global_asm!(".globl wwp_enter", "wwp_enter:", "push rbx", "push rbp", "push r12", "push r13", "push r14", "push r15", "sub rsp, 8", "mov [rdx], rsp", "mov rax, rdi", "mov rdi, rsi", "call rax",
    "2:", "add rsp, 8", "pop r15", "pop r14", "pop r13", "pop r12", "pop rbp", "pop rbx", "ret", ".globl wwp_leave", "wwp_leave:", "mov rsp, rdi", "jmp 2b");
extern "C" { fn wwp_enter(f: unsafe extern "C" fn(*mut c_void), a: *mut c_void, sp: *mut u64); fn wwp_leave(sp: u64) -> !; }
thread_local! { static SP: std::cell::Cell<u64> = const { std::cell::Cell::new(0) }; }
/// Runs a guest thread; `exit_thread` may end it from any depth.
pub fn guest_thread<F: FnOnce()>(f: F) {
    unsafe extern "C" fn go<F: FnOnce()>(p: *mut c_void) { ((*(p as *mut Option<F>)).take().unwrap())() }
    let mut f = Some(f); unsafe { wwp_enter(go::<F>, &mut f as *mut _ as *mut c_void, SP.with(|s| s.as_ptr())) } SP.set(0)
}
pub fn exit_thread() -> ! { let s = SP.get(); assert!(s != 0, "not a guest thread"); unsafe { wwp_leave(s) } }
/// Ends the program at once: exit handlers of the video driver would run while the video thread still uses it.
pub fn quit(code: i32) -> ! { unsafe { _exit(code) } }

// ---- files
/// Maps a file of machine code, read-only and executable. Its pages are shared with the disk cache, like those of a program.
/// On a disk mounted without execution, a copy in memory is used.
pub fn map_code(p: &Path) -> Option<(u64, u64)> { unsafe {
    let f = File::open(p).ok()?; let n = f.metadata().ok()?.len(); let a = mmap(0, n as usize, RX, PRIVATE, f.as_raw_fd(), 0); if a != FAILED { return Some((a, n)) }
    let a = alloc(n); if a == 0 { return None } f.read_exact_at(std::slice::from_raw_parts_mut(a as *mut u8, n as usize), 0).ok()?; (mprotect(a, pages(a, n).1, RX) == 0).then_some((a, n))
} }
pub fn read_at(f: &File, b: &mut [u8], off: u64) -> io::Result<usize> { f.read_at(b, off) }
/// A handle for `read_at`, which does not use the position.
pub fn reopen(f: &File) -> Option<File> { f.try_clone().ok() }
pub fn console() {}
/// Lock files of this user: held by a running game, or by the launcher.
pub fn lock_file(name: &str) -> PathBuf { let d = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|d| d.is_dir()); let n = format!("wwp-recomp-{name}.lock"); d.map(|d| d.join(&n)).unwrap_or_else(|| std::env::temp_dir().join(format!("{}-{n}", unsafe { getuid() }))) }
/// From here on, until the program ends, `locked("game")` is true for everyone.
pub fn mark_game() { static L: Mutex<Option<File>> = Mutex::new(None); if let Ok(f) = File::options().create(true).write(true).truncate(false).open(lock_file("game")) { let _ = f.lock_shared(); *L.lock().unwrap() = Some(f) } }
pub fn locked(name: &str) -> bool { File::options().write(true).open(lock_file(name)).is_ok_and(|f| matches!(f.try_lock(), Err(std::fs::TryLockError::WouldBlock))) }

// ---- time
/// Year, month, weekday (0 = Sunday), day, hour, minute, second, ms.
pub type SysTime = [u16; 8];
#[repr(C)] struct Tm { sec: i32, min: i32, hour: i32, day: i32, mon: i32, year: i32, wday: i32, yday: i32, dst: i32, off: i64, zone: *const c_char }
const TM: Tm = Tm { sec: 0, min: 0, hour: 0, day: 1, mon: 0, year: 70, wday: 0, yday: 0, dst: 0, off: 0, zone: std::ptr::null() };
fn fields(t: &Tm) -> SysTime { [(t.year + 1900) as u16, (t.mon + 1) as u16, t.wday as u16, t.day as u16, t.hour as u16, t.min as u16, t.sec as u16, 0] }
#[allow(dead_code)] pub fn utc(t: i64) -> SysTime { let t = t.clamp(0, 1 << 35); let mut m = TM; unsafe { gmtime_r(&t, &mut m) }; fields(&m) }
pub fn unix(s: &SysTime) -> i64 { let mut m = Tm { sec: s[6] as i32, min: s[5] as i32, hour: s[4] as i32, day: s[3] as i32, mon: s[1] as i32 - 1, year: s[0] as i32 - 1900, ..TM }; unsafe { timegm(&mut m) } }
pub fn local(t: i64) -> SysTime { static Z: std::sync::Once = std::sync::Once::new(); Z.call_once(|| unsafe { tzset() }); let t = t.clamp(0, 1 << 35); let mut m = TM; unsafe { localtime_r(&t, &mut m) }; fields(&m) }

// ---- libraries, opened while running: the program starts without them and can say what is missing
/// The first of `names` that exists.
pub fn open_library(names: &[&str]) -> Result<usize, String> { for n in names { let c = CString::new(*n).unwrap(); let h = unsafe { dlopen(c.as_ptr(), 2) }; if !h.is_null() { return Ok(h as usize) } } Err(format!("the library {} is not installed", names[0])) }
pub fn symbol(h: usize, n: &str) -> Option<usize> { let c = CString::new(n).unwrap(); let p = unsafe { dlsym(h as *mut c_void, c.as_ptr()) }; (!p.is_null()).then_some(p as usize) }
/// `library! { Name: "lib.so.1"; fn f(int) -> int; }`: a structure with those functions, loaded once by `Name::get()`.
macro_rules! library { ($s:ident: $($lib:literal),+; $(fn $n:ident($($t:ty),*) $(-> $r:ty)?;)*) => {
    #[allow(non_snake_case)] pub struct $s { $(pub $n: unsafe extern "C" fn($($t),*) $(-> $r)?),* }
    impl $s { pub fn get() -> Result<&'static $s, String> { static L: std::sync::OnceLock<Result<$s, String>> = std::sync::OnceLock::new();
        L.get_or_init(|| { let h = crate::sys::open_library(&[$($lib),+])?; Ok($s { $($n: unsafe { std::mem::transmute::<usize, unsafe extern "C" fn($($t),*) $(-> $r)?>(crate::sys::symbol(h, stringify!($n)).ok_or(concat!(stringify!($n), " is missing in the system's libraries"))?) }),* }) }).as_ref().map_err(Clone::clone) } }
} }
pub(crate) use library;

#[cfg(test)] mod tests {
    use super::*;
    #[test] fn dates() { let s = utc(1_709_210_096); assert_eq!(s, [2024, 2, 4, 29, 12, 34, 56, 0]); assert_eq!(unix(&s), 1_709_210_096); assert!((unix(&local(1_709_210_096)) - 1_709_210_096).abs() <= 14 * 3600) }
    #[test] fn a_thread_ends_from_deep_inside() { #[inline(never)] fn deep(n: u32) { if n == 0 { exit_thread() } deep(n - 1); std::hint::black_box(n); } let r = std::thread::spawn(|| { guest_thread(|| { deep(50); unreachable!() }); 7 }).join(); assert_eq!(r.unwrap(), 7); std::thread::spawn(|| guest_thread(|| ())).join().unwrap() }
    #[test] fn reserved_memory() { let at = 0x30_0000_0000; assert!(reserve(at, 1 << 30)); assert!(!reserve(at + 4096, 4096)); assert!(commit(at + 100, 5000)); let p = (at + 100) as *mut u8; unsafe { *p = 7; assert!(commit(at, 1 << 20)); assert_eq!(*p, 7); decommit(at, 1 << 20); assert!(commit(at, 1 << 20)); assert_eq!(*p, 0) } }
    #[test] fn locks() { let n = format!("test-{}", std::process::id()); assert!(!locked(&n)); let f = File::create(lock_file(&n)).unwrap(); assert!(!locked(&n)); f.lock().unwrap(); assert!(locked(&n)); drop(f); assert!(!locked(&n)); let _ = std::fs::remove_file(lock_file(&n)); }
}
