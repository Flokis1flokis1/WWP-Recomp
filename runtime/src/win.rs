//! Minimal Win32 bindings.
#![allow(non_snake_case)]
#[link(name = "kernel32")]
extern "system" {
    pub fn VirtualAlloc(a: u64, s: usize, t: u32, p: u32) -> u64;
    pub fn VirtualFree(a: u64, s: usize, t: u32) -> i32;
    pub fn AddVectoredExceptionHandler(first: u32, h: unsafe extern "system" fn(*mut ExcPtrs) -> i32) -> usize;
    pub fn ExitThread(c: u32) -> !;
}
#[repr(C)] pub struct ExcRecord { pub code: u32, pub flags: u32, pub next: usize, pub addr: u64, pub n: u32, pub info: [u64; 15] }
#[repr(C)] pub struct ExcPtrs { pub rec: *mut ExcRecord, pub ctx: *mut u8 }
#[link(name = "kernel32")] extern "system" {
    fn CreateFileMappingW(f: isize, s: usize, p: u32, hi: u32, lo: u32, n: usize) -> usize; fn MapViewOfFile(m: usize, a: u32, hi: u32, lo: u32, n: usize) -> u64;
    fn AttachConsole(p: u32) -> i32; fn AllocConsole() -> i32; fn GetStdHandle(n: u32) -> usize;
}
/// Maps a file of machine code, read-only and executable. Its pages are shared with the disk cache, like those of a program.
pub fn map_code(p: &std::path::Path) -> Option<(u64, u64)> { use std::os::windows::io::AsRawHandle;
    let f = std::fs::File::open(p).ok()?; let n = f.metadata().ok()?.len();
    // The mapping needs execute access to the file, which File::open does not ask for.
    use std::os::windows::fs::OpenOptionsExt; let f = std::fs::File::options().access_mode(0xA000_0000).open(p).ok().unwrap_or(f);
    unsafe { let m = CreateFileMappingW(f.as_raw_handle() as isize, 0, 0x20, 0, 0, 0); if m == 0 { return None } let a = MapViewOfFile(m, 0x24, 0, 0, 0); (a != 0).then_some((a, n)) }
}
/// This is a window program; its text modes borrow the terminal that started them, or open one.
pub fn console() { unsafe { if matches!(GetStdHandle(-11i32 as u32), 0 | usize::MAX) && AttachConsole(u32::MAX) == 0 { AllocConsole(); } } }
pub const RESERVE: u32 = 0x2000; pub const COMMIT: u32 = 0x1000; pub const RW: u32 = 4;
