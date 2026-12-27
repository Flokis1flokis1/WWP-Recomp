//! A pair of Joy-Cons over Bluetooth, read straight from Windows' HID driver and joined into one controller.
//! Nothing is written after the setup: it halves the report rate (one every 30 ms on the pair this was tested with).
use crate::{input::*, log};
use std::{ffi::c_void, sync::{atomic::{AtomicBool, Ordering::SeqCst}, Mutex}, time::{Duration, Instant}};
type H = *mut c_void;
#[repr(C)] struct Overlapped { a: usize, b: usize, at: u64, event: H }
#[link(name = "kernel32")] extern "system" {
    fn CreateFileW(p: *const u16, access: u32, share: u32, sec: H, how: u32, flags: u32, t: H) -> H; fn CloseHandle(h: H) -> i32; fn CreateEventW(s: H, manual: i32, init: i32, n: H) -> H;
    fn ReadFile(h: H, b: *mut u8, n: u32, r: *mut u32, o: *mut Overlapped) -> i32; fn WriteFile(h: H, b: *const u8, n: u32, r: *mut u32, o: *mut Overlapped) -> i32;
    fn WaitForSingleObject(h: H, ms: u32) -> u32; fn CancelIoEx(h: H, o: *mut Overlapped) -> i32; fn GetOverlappedResult(h: H, o: *mut Overlapped, n: *mut u32, wait: i32) -> i32; fn GetLastError() -> u32;
    fn LoadLibraryA(n: *const u8) -> usize; fn GetProcAddress(h: usize, n: *const u8) -> usize;
}
struct Dev { h: H, event: H, count: u8 }
impl Drop for Dev { fn drop(&mut self) { unsafe { CloseHandle(self.h); CloseHandle(self.event); } } }
impl Dev {
    unsafe fn open(path: &[u16]) -> Option<Dev> {
        let nil = std::ptr::null_mut(); let h = CreateFileW(path.as_ptr(), 0xC000_0000, 3, nil, 3, 0x4000_0000, nil); if h as isize == -1 { return None }
        Some(Dev { h, event: CreateEventW(nil, 1, 0, nil), count: 0 })
    }
    /// Finishes an overlapped transfer: Ok(0) when nothing came within `ms`, Err when the device is gone.
    unsafe fn finish(&self, o: &mut Overlapped, started: i32, ms: u32) -> Result<usize, u32> {
        if started == 0 { let e = GetLastError(); if e != 997 { return Err(e) } if WaitForSingleObject(self.event, ms) != 0 { CancelIoEx(self.h, o); } }
        let mut n = 0; if GetOverlappedResult(self.h, o, &mut n, 1) != 0 { return Ok(n as usize) } match GetLastError() { 995 => Ok(0), e => Err(e) }
    }
    unsafe fn read(&self, b: &mut [u8; 362], ms: u32) -> Result<usize, u32> { let mut o = Overlapped { a: 0, b: 0, at: 0, event: self.event }; let s = ReadFile(self.h, b.as_mut_ptr(), 362, std::ptr::null_mut(), &mut o); self.finish(&mut o, s, ms) }
    /// Sends a subcommand and waits for its answer; the reply's data, or None if it never answers.
    unsafe fn ask(&mut self, sub: u8, data: &[u8]) -> Result<Option<Vec<u8>>, u32> {
        let mut m = [0u8; 49]; m[..10].copy_from_slice(&[1, self.count & 15, 0, 1, 0x40, 0x40, 0, 1, 0x40, 0x40]); m[10] = sub; m[11..11 + data.len()].copy_from_slice(data); self.count = self.count.wrapping_add(1);
        let mut o = Overlapped { a: 0, b: 0, at: 0, event: self.event }; let s = WriteFile(self.h, m.as_ptr(), 49, std::ptr::null_mut(), &mut o); self.finish(&mut o, s, 500)?;
        let (t, mut b) = (Instant::now(), [0; 362]); while t.elapsed() < Duration::from_millis(600) { let n = self.read(&mut b, 200)?; if n >= 49 && b[0] == 0x21 && b[14] == sub { return Ok(Some(b[15..49].to_vec())) } } Ok(None)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)] struct Cal { mid: [i32; 2], up: [i32; 2], down: [i32; 2] }
/// Two 12-bit values in three bytes.
fn pair(b: &[u8]) -> [i32; 2] { [b[0] as i32 | (b[1] as i32 & 15) << 8, b[1] as i32 >> 4 | (b[2] as i32) << 4] }
/// Left: above, centre, below. Right: centre, below, above.
fn cal(b: &[u8], right: bool) -> Option<Cal> {
    let p = [pair(b), pair(&b[3..]), pair(&b[6..])]; let c = if right { Cal { mid: p[0], down: p[1], up: p[2] } } else { Cal { up: p[0], mid: p[1], down: p[2] } };
    let ok = (0..2).all(|i| (0x400..0xc00).contains(&c.mid[i]) && [c.up[i], c.down[i]].iter().all(|r| (0x200..=0x900).contains(r))); ok.then_some(c)
}
const DEFAULT: Cal = Cal { mid: [0x800; 2], up: [0x500; 2], down: [0x500; 2] };
unsafe fn calibration(d: &mut Dev, right: bool) -> Result<Cal, u32> {
    let mut rom = |a: u16, n: u8| d.ask(0x10, &[a as u8, (a >> 8) as u8, 0, 0, n]).map(|r| r.map(|r| r[5..5 + n as usize].to_vec()));
    // The user's own calibration, marked by b2 a1, wins over the factory's.
    if let Some(u) = rom(if right { 0x801b } else { 0x8010 }, 11)? { if u[..2] == [0xb2, 0xa1] { if let Some(c) = cal(&u[2..], right) { return Ok(c) } } }
    Ok(rom(if right { 0x6046 } else { 0x603d }, 9)?.and_then(|f| cal(&f, right)).unwrap_or(DEFAULT))
}
/// Reports 0x21 and 0x30 start alike: three button bytes at 3, the sticks at 6 and 9. Each half only fills in its own side.
fn parse(b: &[u8], right: bool, c: &Cal) -> Pad {
    let (own, map): (u8, [(u8, u32); 10]) = if right { (b[3], [(1, Y), (2, X), (4, B), (8, A), (0x40, R), (0x80, ZR), (0, 0), (0, 0), (0, 0), (0, 0)]) } else { (b[5], [(1, DOWN), (2, UP), (4, RIGHT), (8, LEFT), (0x40, L), (0x80, ZL), (0, 0), (0, 0), (0, 0), (0, 0)]) };
    let mut p = Pad::default(); for (m, n) in map { if own & m != 0 { p.buttons |= 1 << n } }
    for (m, n) in if right { [(2, PLUS), (4, RS)] } else { [(1, MINUS), (8, LS)] } { if b[4] & m != 0 { p.buttons |= 1 << n } }
    let v = pair(&b[if right { 9 } else { 6 }..]); let s = |i: usize| { let d = v[i] - c.mid[i]; d * 32767 / if d > 0 { c.up[i] } else { c.down[i] } }; let s = stick(s(0), s(1)); if right { p.r = s } else { p.l = s } p
}

static HALF: Mutex<[Pad; 2]> = Mutex::new([Pad { buttons: 0, l: [0; 2], r: [0; 2] }; 2]);
static BUSY: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];
pub fn state() -> Pad { let h = HALF.lock().unwrap(); merge(h[0], h[1]) }

unsafe fn follow(path: &[u16], right: bool) -> Result<(), u32> {
    let Some(mut d) = Dev::open(path) else { return Err(GetLastError()) }; let name = if right { "Joy-Con (R)" } else { "Joy-Con (L)" };
    let c = calibration(&mut d, right)?; d.ask(0x40, &[0])?; d.ask(0x30, &[1])?; d.ask(3, &[0x30])?; // no motion data, player 1 light, full reports
    log!("controle: {name} conectado"); let (mut b, mut good, mut asked) = ([0; 362], Instant::now(), Instant::now());
    loop { let r = d.read(&mut b, 200);
        match r { Ok(n) if n >= 12 && matches!(b[0], 0x21 | 0x30) => { good = Instant::now(); HALF.lock().unwrap()[right as usize] = parse(&b, right, &c) }
            Err(e) => { log!("controle: {name} desconectado"); return Err(e) }
            _ if good.elapsed() > Duration::from_millis(500) => { HALF.lock().unwrap()[right as usize] = Pad::default(); if asked.elapsed() > Duration::from_secs(2) { asked = Instant::now(); d.ask(3, &[0x30])?; } } // silent or back in the simple mode
            _ => {} } }
}
/// 0 = left, 1 = right, from the device path (Bluetooth: vid&0002057e_pid&2006).
fn side(path: &str) -> Option<usize> { let p = path.to_lowercase(); if !p.contains("057e") { return None } if p.contains("pid&2006") || p.contains("pid_2006") { Some(0) } else if p.contains("pid&2007") || p.contains("pid_2007") { Some(1) } else { None } }
/// Looks for Joy-Cons every two seconds, so they may be turned on (or come back) at any time.
pub fn start() { std::thread::spawn(|| unsafe {
    let h = LoadLibraryA(b"cfgmgr32.dll\0".as_ptr()); let f = |n: &[u8]| GetProcAddress(h, n.as_ptr()); let list = f(b"CM_Get_Device_Interface_ListW\0"); if h == 0 || list == 0 { return }
    let list: unsafe extern "system" fn(*const [u8; 16], *const u16, *mut u16, u32, u32) -> u32 = std::mem::transmute(list);
    const HID: [u8; 16] = [0xb2, 0x55, 0x1e, 0x4d, 0x6f, 0xf1, 0xcf, 0x11, 0x88, 0xcb, 0, 0x11, 0x11, 0, 0, 0x30];
    let mut buf = vec![0u16; 32768];
    loop {
        if !BUSY.iter().all(|b| b.load(SeqCst)) && list(&HID, std::ptr::null(), buf.as_mut_ptr(), buf.len() as u32, 0) == 0 {
            for p in buf.split(|c| *c == 0).take_while(|p| !p.is_empty()) { let Some(s) = side(&String::from_utf16_lossy(p)) else { continue }; if BUSY[s].swap(true, SeqCst) { continue }
                let mut p = p.to_vec(); p.push(0); std::thread::spawn(move || { let _ = follow(&p, s == 1); HALF.lock().unwrap()[s] = Pad::default(); BUSY[s].store(false, SeqCst) }); }
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}); }

#[cfg(test)] mod tests {
    use super::*;
    fn hex(s: &str) -> Vec<u8> { (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect() }
    #[test] fn real_reports_at_rest() { // as sent by the pair this was written for
        let (r, l) = (hex("309860000000000880ff0780"), hex("30966000000000f87f000880")); assert_eq!(parse(&r, true, &DEFAULT), Pad::default()); assert_eq!(parse(&l, false, &DEFAULT), Pad::default()) }
    #[test] fn calibration_bytes() { assert_eq!(cal(&hex("000550000880c8844c"), false), Some(Cal { mid: [0x800; 2], up: [0x500; 2], down: [0x4c8; 2] })); assert_eq!(cal(&hex("000880c8844c000550"), true), Some(Cal { mid: [0x800; 2], up: [0x500; 2], down: [0x4c8; 2] })); assert_eq!(cal(&[0xff; 9], true), None) }
    #[test] fn halves_only_fill_their_side() { let mut b = hex("30966048034200f87f000880"); let l = parse(&b, false, &DEFAULT); assert_eq!(l.buttons, 1 << UP | 1 << L | 1 << MINUS); let r = parse(&b, true, &DEFAULT); assert_eq!(r.buttons, 1 << A | 1 << R | 1 << PLUS);
        b[6..9].copy_from_slice(&[0, 0xf0, 0xff]); assert_eq!(parse(&b, false, &DEFAULT).l, [-32767, 32767]) }
    #[test] fn paths() { assert_eq!(side(r"\\?\HID#{00001124}_VID&0002057e_PID&2007#9"), Some(1)); assert_eq!(side("hid#vid_057e&pid_2006#1"), Some(0)); assert_eq!(side("hid#vid_057e&pid_2009#1"), None); assert_eq!(side("hid#vid_2dc8&pid_2006#1"), None) }
}
