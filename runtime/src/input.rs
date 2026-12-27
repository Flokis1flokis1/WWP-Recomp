//! Keyboard and gamepad -> Pro Controller state for player 1.
//! Joy-Cons have their own reader (`joycon`). Gamepads: XInput first, then any pad Windows exposes through winmm (PlayStation button order).
use crate::{gl, log};
use std::{sync::{atomic::{AtomicU64, Ordering::SeqCst}, Mutex, OnceLock}, time::{Duration, Instant}};
#[derive(Clone, Copy, Default, PartialEq, Debug)] pub struct Pad { pub buttons: u64, pub l: [i32; 2], pub r: [i32; 2] }

pub const A: u32 = 0; pub const B: u32 = 1; pub const X: u32 = 2; pub const Y: u32 = 3; pub const LS: u32 = 4; pub const RS: u32 = 5; pub const L: u32 = 6; pub const R: u32 = 7; pub const ZL: u32 = 8; pub const ZR: u32 = 9; pub const PLUS: u32 = 10; pub const MINUS: u32 = 11;
pub const LEFT: u32 = 12; pub const UP: u32 = 13; pub const RIGHT: u32 = 14; pub const DOWN: u32 = 15;
const NAMES: [&str; 16] = ["A", "B", "X", "Y", "LS", "RS", "L", "R", "ZL", "ZR", "PLUS", "MINUS", "LEFT", "UP", "RIGHT", "DOWN"];
/// Windows virtual key -> button. Bits 16..19 / 20..23 are the left / right stick (left, up, right, down).
const KEYS: &[(i32, u32)] = &[(0x0D, A), (0x20, A), (0x08, B), (0x1B, B), (0x43, X), (0x56, Y), (0x51, L), (0x45, R), (0x31, ZL), (0x33, ZR), (0x09, PLUS), (0x10, MINUS),
    (0x25, LEFT), (0x26, UP), (0x27, RIGHT), (0x28, DOWN), (0x41, 16), (0x57, 17), (0x44, 18), (0x53, 19), (0x4A, 20), (0x49, 21), (0x4C, 22), (0x4B, 23)];
/// GC_MAP="0D:0,20:0,...": Windows key (hexadecimal) and button number, instead of `KEYS`.
pub fn parse_map(s: &str) -> Vec<(i32, u32)> { s.split(',').filter_map(|e| { let (k, b) = e.split_once(':')?; Some((i32::from_str_radix(k.trim(), 16).ok().filter(|k| (1..255).contains(k))?, b.trim().parse().ok().filter(|b| *b < 24)?)) }).collect() }
pub fn default_map() -> Vec<(i32, u32)> { KEYS.to_vec() }
fn keys() -> &'static [(i32, u32)] { static M: OnceLock<Vec<(i32, u32)>> = OnceLock::new(); M.get_or_init(|| { let m = parse_map(&std::env::var("GC_MAP").unwrap_or_default()); if m.is_empty() { default_map() } else { m } }) }
/// GC_PAD=letra: the gamepad button printed A is A, instead of the one in the console's A position. Joy-Cons are always right.
fn by_letter(mut p: Pad) -> Pad { static ON: OnceLock<bool> = OnceLock::new(); if *ON.get_or_init(|| std::env::var("GC_PAD").is_ok_and(|v| v == "letter")) { p.buttons = swap(p.buttons) } p }
fn swap(b: u64) -> u64 { b & !15 | (b & 5) << 1 | (b & 10) >> 1 }
const MAX: i32 = 32767;

fn axis(p: &mut [i32; 2], b: u64) { let d = |n: u64, m: u64| ((b >> m & 1) as i32 - (b >> n & 1) as i32) * MAX; let (x, y) = (d(0, 2), d(3, 1)); if x != 0 { p[0] = x } if y != 0 { p[1] = y } }
fn keyboard(map: &[(i32, u32)], down: impl Fn(i32) -> bool) -> Pad { let mut p = Pad::default(); for (k, b) in map { if down(*k) { p.buttons |= 1 << b } } let s = p.buttons >> 16; axis(&mut p.l, s & 15); axis(&mut p.r, s >> 4 & 15); p.buttons &= 0xffff; p }
/// The console also reports stick directions as buttons.
fn finish(mut p: Pad) -> Pad { for (s, at) in [(p.l, 16), (p.r, 20)] { for (i, on) in [s[0] < -MAX / 2, s[1] > MAX / 2, s[0] > MAX / 2, s[1] < -MAX / 2].into_iter().enumerate() { p.buttons |= (on as u64) << (at + i) } } p }
pub fn merge(a: Pad, b: Pad) -> Pad { let s = |x: [i32; 2], y: [i32; 2]| if x == [0, 0] { y } else { x }; Pad { buttons: a.buttons | b.buttons, l: s(a.l, b.l), r: s(a.r, b.r) } }
pub fn stick(x: i32, y: i32) -> [i32; 2] { if (x as i64).pow(2) + (y as i64).pow(2) < 7000i64.pow(2) { [0, 0] } else { [x.clamp(-MAX, MAX), y.clamp(-MAX, MAX)] } }

#[repr(C)] #[derive(Default)] struct XState { packet: u32, buttons: u16, lt: u8, rt: u8, lx: i16, ly: i16, rx: i16, ry: i16 }
/// By position, as on the console: the right-hand face button is A.
fn xinput(s: &XState) -> Pad {
    let map = [(0x2000, A), (0x1000, B), (0x8000, X), (0x4000, Y), (0x40, LS), (0x80, RS), (0x100, L), (0x200, R), (0x10, PLUS), (0x20, MINUS), (4, LEFT), (1, UP), (8, RIGHT), (2, DOWN)];
    let mut b = 0; for (m, n) in map { if s.buttons & m != 0 { b |= 1 << n } } if s.lt > 60 { b |= 1 << ZL } if s.rt > 60 { b |= 1 << ZR }
    Pad { buttons: b, l: stick(s.lx as i32, s.ly as i32), r: stick(s.rx as i32, s.ry as i32) }
}
#[repr(C)] #[derive(Default)] struct Joy { size: u32, flags: u32, x: u32, y: u32, z: u32, r: u32, u: u32, v: u32, buttons: u32, n: u32, pov: u32, r1: u32, r2: u32 }
fn joy(j: &Joy) -> Pad {
    let map = [Y, B, A, X, L, R, ZL, ZR, MINUS, PLUS, LS, RS]; let mut b = 0; for (i, n) in map.iter().enumerate() { if j.buttons >> i & 1 != 0 { b |= 1 << n } }
    if j.pov < 36000 { let q = (j.pov + 2250) / 4500 % 8; if matches!(q, 7 | 0 | 1) { b |= 1 << UP } if matches!(q, 1..=3) { b |= 1 << RIGHT } if matches!(q, 3..=5) { b |= 1 << DOWN } if matches!(q, 5..=7) { b |= 1 << LEFT } }
    let c = |v: u32| v as i32 - 32768; Pad { buttons: b, l: stick(c(j.x), -c(j.y)), r: stick(c(j.z), -c(j.r)) }
}
#[link(name = "user32")] extern "system" { fn GetAsyncKeyState(k: i32) -> i16; fn GetForegroundWindow() -> usize; }
#[link(name = "winmm")] extern "system" { fn joyGetPosEx(i: u32, j: *mut Joy) -> u32; fn joyGetDevCapsA(i: usize, c: *mut [u16; 202], n: u32) -> u32; }
#[link(name = "kernel32")] extern "system" { fn LoadLibraryA(n: *const u8) -> usize; fn GetProcAddress(h: usize, n: *const u8) -> usize; }

static PAD: Mutex<Pad> = Mutex::new(Pad { buttons: 0, l: [0; 2], r: [0; 2] });
/// Pads are polled off the game thread: asking for an absent one can take milliseconds.
pub fn start() { crate::joycon::start(); std::thread::spawn(|| unsafe {
    let h = [&b"xinput1_4.dll\0"[..], b"xinput9_1_0.dll\0"].iter().map(|n| LoadLibraryA(n.as_ptr())).find(|h| *h != 0).unwrap_or(0); let f = if h != 0 { GetProcAddress(h, b"XInputGetState\0".as_ptr()) } else { 0 };
    let get: Option<unsafe extern "system" fn(u32, *mut XState) -> u32> = if f != 0 { Some(std::mem::transmute(f)) } else { None };
    let read = |src: u32| -> Option<Pad> { if src < 4 { let mut s = XState::default(); (get?(src, &mut s) == 0).then(|| xinput(&s)) } else {
        let mut c = [0u16; 202]; if joyGetDevCapsA(src as usize - 4, &mut c, 404) == 0 && c[0] == 0x057e && matches!(c[1], 0x2006 | 0x2007) { return None } // half a controller, and `joycon` has it
        let mut j = Joy { size: 52, flags: 0xff, ..Default::default() }; (joyGetPosEx(src - 4, &mut j) == 0).then(|| joy(&j)) } };
    loop { // look for a pad, then follow it until it goes away
        let Some(src) = (0..20).find(|s| read(*s).is_some()) else { std::thread::sleep(Duration::from_secs(2)); continue };
        log!("input: gamepad {} connected", if src < 4 { "XInput" } else { "generic" });
        while let Some(p) = read(src) { *PAD.lock().unwrap() = by_letter(p); std::thread::sleep(Duration::from_millis(1)) }
        *PAD.lock().unwrap() = Pad::default(); log!("input: gamepad disconnected");
    }
}); }
/// GC_KEYS="1900:L+R,2000:A": hold those buttons for six frames from the given frame (automated tests).
fn script(s: &str) -> Vec<(u64, u64)> { s.split(',').filter_map(|e| { let (f, b) = e.split_once(':')?; let m = b.split('+').filter_map(|n| NAMES.iter().position(|x| *x == n)).fold(0, |m, i| m | 1 << i); Some((f.trim().parse().ok()?, m)) }).collect() }

fn pads() -> Pad { merge(*PAD.lock().unwrap(), crate::joycon::state()) }
/// `--controllers`: shows what the gamepads send, without the game.
pub fn monitor() { start(); println!("Press the buttons and move the sticks. Ctrl+C quits."); let mut old = Pad::default(); loop { let p = pads(); if p != old { old = p; let b: Vec<_> = (0..16).filter(|i| p.buttons >> i & 1 != 0).map(|i| NAMES[i]).collect(); println!("buttons: {:<24} left: {:>4}% {:>4}%   right: {:>4}% {:>4}%", b.join("+"), p.l[0] * 100 / MAX, p.l[1] * 100 / MAX, p.r[0] * 100 / MAX, p.r[1] * 100 / MAX) } std::thread::sleep(Duration::from_millis(5)) } }

static SAMPLE: AtomicU64 = AtomicU64::new(1);
pub fn state() -> (u64, Pad) {
    static LAST: Mutex<Option<(Instant, Pad)>> = Mutex::new(None); static SCRIPT: OnceLock<Vec<(u64, u64)>> = OnceLock::new();
    let mut g = LAST.lock().unwrap(); if let Some((t, p)) = *g { if t.elapsed() < Duration::from_millis(2) { return (SAMPLE.load(SeqCst), p) } }
    let w = gl::hwnd(); let focus = w != 0 && unsafe { GetForegroundWindow() } == w;
    let map = keys(); let alt = unsafe { GetAsyncKeyState(0x12) } < 0; /* Alt+Enter is the window's */ let keys: Vec<bool> = map.iter().map(|k| unsafe { GetAsyncKeyState(k.0) } as u16 & 0x8001 != 0).collect(); // low bit: tapped since the last read
    let mut p = keyboard(map, |k| focus && !alt && map.iter().zip(&keys).any(|(e, d)| e.0 == k && *d)); if focus { p = merge(p, pads()) }
    let s = SCRIPT.get_or_init(|| script(&std::env::var("GC_KEYS").unwrap_or_default())); if !s.is_empty() { let f = crate::nvn::frames(); for (at, b) in s { if (*at..at + 6).contains(&f) { p.buttons |= b } } }
    let p = finish(p); *g = Some((Instant::now(), p)); (SAMPLE.fetch_add(1, SeqCst) + 1, p)
}

#[cfg(test)] mod tests {
    use super::*;
    #[test] fn keys() { let p = finish(keyboard(KEYS, |k| [0x51, 0x45, 0x41, 0x57].contains(&k))); assert_eq!(p.buttons, 1 << L | 1 << R | 1 << 16 | 1 << 17); assert_eq!(p.l, [-MAX, MAX]); assert_eq!(p.r, [0, 0]) }
    #[test] fn opposite_keys_cancel() { assert_eq!(keyboard(KEYS, |k| k == 0x41 || k == 0x44).l, [0, 0]) }
    #[test] fn own_map() { let m = parse_map("5A:0, 0d:16,zz:1,41:99,70"); assert_eq!(m, [(0x5A, A), (0x0D, 16)]); assert_eq!(keyboard(&m, |k| k == 0x5A).buttons, 1 << A); assert_eq!(keyboard(&m, |k| k == 0x0D).l, [-MAX, 0]) }
    #[test] fn letters() { assert_eq!(swap(1 << A | 1 << X | 1 << L), 1 << B | 1 << Y | 1 << L); assert_eq!(swap(swap(0xfff5)), 0xfff5) }
    #[test] fn xbox_by_position() { let p = xinput(&XState { buttons: 0x2000 | 0x300, rt: 255, lx: 3000, ry: -32768, ..Default::default() }); assert_eq!(p.buttons, 1 << A | 1 << L | 1 << R | 1 << ZR); assert_eq!((p.l, p.r), ([0, 0], [0, -MAX])) }
    #[test] fn generic_pov() { let c = 32768; let j = |pov| joy(&Joy { x: c, y: c, z: c, r: c, pov, buttons: 0x30, ..Default::default() }).buttons; let lr = 1 << L | 1 << R; assert_eq!(j(65535), lr); assert_eq!(j(0), lr | 1 << UP); assert_eq!(j(31500), lr | 1 << UP | 1 << LEFT); assert_eq!(j(18000), lr | 1 << DOWN) }
    #[test] fn scripts() { assert_eq!(script("1900:L+R,20:A"), [(1900, 1 << L | 1 << R), (20, 1)]); assert!(script("").is_empty()) }
}
