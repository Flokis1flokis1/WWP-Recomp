//! Keyboard and gamepad -> Pro Controller state for player 1.
//! The devices themselves are read by `input_win.rs` and `input_linux.rs`.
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
/// GC_PAD=letter: the gamepad button printed A is A, instead of the one in the console's A position. Joy-Cons are always right.
fn by_letter(mut p: Pad) -> Pad { static ON: OnceLock<bool> = OnceLock::new(); if *ON.get_or_init(|| std::env::var("GC_PAD").is_ok_and(|v| v == "letter")) { p.buttons = swap(p.buttons) } p }
fn swap(b: u64) -> u64 { b & !15 | (b & 5) << 1 | (b & 10) >> 1 }
const MAX: i32 = 32767;

fn axis(p: &mut [i32; 2], b: u64) { let d = |n: u64, m: u64| ((b >> m & 1) as i32 - (b >> n & 1) as i32) * MAX; let (x, y) = (d(0, 2), d(3, 1)); if x != 0 { p[0] = x } if y != 0 { p[1] = y } }
fn keyboard(map: &[(i32, u32)], down: impl Fn(i32) -> bool) -> Pad { let mut p = Pad::default(); for (k, b) in map { if down(*k) { p.buttons |= 1 << b } } let s = p.buttons >> 16; axis(&mut p.l, s & 15); axis(&mut p.r, s >> 4 & 15); p.buttons &= 0xffff; p }
/// The console also reports stick directions as buttons.
fn finish(mut p: Pad) -> Pad { for (s, at) in [(p.l, 16), (p.r, 20)] { for (i, on) in [s[0] < -MAX / 2, s[1] > MAX / 2, s[0] > MAX / 2, s[1] < -MAX / 2].into_iter().enumerate() { p.buttons |= (on as u64) << (at + i) } } p }
pub fn merge(a: Pad, b: Pad) -> Pad { let s = |x: [i32; 2], y: [i32; 2]| if x == [0, 0] { y } else { x }; Pad { buttons: a.buttons | b.buttons, l: s(a.l, b.l), r: s(a.r, b.r) } }
pub fn stick(x: i32, y: i32) -> [i32; 2] { if (x as i64).pow(2) + (y as i64).pow(2) < 7000i64.pow(2) { [0, 0] } else { [x.clamp(-MAX, MAX), y.clamp(-MAX, MAX)] } }

/// Pads are read off the game thread. `pads()`: everything connected, joined; `keys_down()`: the keyboard, while the game window is in front.
#[cfg_attr(windows, path = "input_win.rs")] #[cfg_attr(not(windows), path = "input_linux.rs")] mod devices;
pub use devices::{pads, start};
#[cfg(not(windows))] pub use devices::start_pads;
/// GC_KEYS="1900:L+R,2000:A": hold those buttons for six frames from the given frame (automated tests).
fn script(s: &str) -> Vec<(u64, u64)> { s.split(',').filter_map(|e| { let (f, b) = e.split_once(':')?; let m = b.split('+').filter_map(|n| NAMES.iter().position(|x| *x == n)).fold(0, |m, i| m | 1 << i); Some((f.trim().parse().ok()?, m)) }).collect() }

/// What the gamepads send, as text.
pub fn describe(p: &Pad) -> String { let b: Vec<_> = (0..16).filter(|i| p.buttons >> i & 1 != 0).map(|i| NAMES[i]).collect(); format!("buttons: {:<24} left: {:>4}% {:>4}%   right: {:>4}% {:>4}%", b.join("+"), p.l[0] * 100 / MAX, p.l[1] * 100 / MAX, p.r[0] * 100 / MAX, p.r[1] * 100 / MAX) }
/// `--controllers`: shows it without the game.
pub fn monitor() { #[cfg(windows)] start(); #[cfg(not(windows))] start_pads(); println!("Press the buttons and move the sticks. Ctrl+C quits."); let mut old = Pad::default(); loop { let p = pads(); if p != old { old = p; println!("{}", describe(&p)) } std::thread::sleep(Duration::from_millis(5)) } }

static SAMPLE: AtomicU64 = AtomicU64::new(1);
pub fn state() -> (u64, Pad) {
    static LAST: Mutex<Option<(Instant, Pad)>> = Mutex::new(None); static SCRIPT: OnceLock<Vec<(u64, u64)>> = OnceLock::new();
    let mut g = LAST.lock().unwrap(); if let Some((t, p)) = *g { if t.elapsed() < Duration::from_millis(2) { return (SAMPLE.load(SeqCst), p) } }
    let map = keys(); let keys = devices::keys_down(map.iter().map(|k| k.0));
    let mut p = keyboard(map, |k| map.iter().zip(&keys).any(|(e, d)| e.0 == k && *d)); if gl::in_front() { p = merge(p, pads()) }
    let s = SCRIPT.get_or_init(|| script(&std::env::var("GC_KEYS").unwrap_or_default())); if !s.is_empty() { let f = crate::nvn::frames(); for (at, b) in s { if (*at..at + 6).contains(&f) { p.buttons |= b } } }
    let p = finish(p); *g = Some((Instant::now(), p)); (SAMPLE.fetch_add(1, SeqCst) + 1, p)
}

#[cfg(test)] mod tests {
    use super::*;
    #[test] fn keys() { let p = finish(keyboard(KEYS, |k| [0x51, 0x45, 0x41, 0x57].contains(&k))); assert_eq!(p.buttons, 1 << L | 1 << R | 1 << 16 | 1 << 17); assert_eq!(p.l, [-MAX, MAX]); assert_eq!(p.r, [0, 0]) }
    #[test] fn opposite_keys_cancel() { assert_eq!(keyboard(KEYS, |k| k == 0x41 || k == 0x44).l, [0, 0]) }
    #[test] fn own_map() { let m = parse_map("5A:0, 0d:16,zz:1,41:99,70"); assert_eq!(m, [(0x5A, A), (0x0D, 16)]); assert_eq!(keyboard(&m, |k| k == 0x5A).buttons, 1 << A); assert_eq!(keyboard(&m, |k| k == 0x0D).l, [-MAX, 0]) }
    #[test] fn letters() { assert_eq!(swap(1 << A | 1 << X | 1 << L), 1 << B | 1 << Y | 1 << L); assert_eq!(swap(swap(0xfff5)), 0xfff5) }
    #[test] fn scripts() { assert_eq!(script("1900:L+R,20:A"), [(1900, 1 << L | 1 << R), (20, 1)]); assert!(script("").is_empty()) }
}
