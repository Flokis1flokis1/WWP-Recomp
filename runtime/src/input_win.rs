//! Gamepads and keyboard on Windows: XInput first, then any pad Windows exposes through winmm (PlayStation button order). Joy-Cons: `joycon`.
use super::*;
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
#[link(name = "user32")] extern "system" { fn GetAsyncKeyState(k: i32) -> i16; }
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
pub fn pads() -> Pad { merge(*PAD.lock().unwrap(), crate::joycon::state()) }
/// For each key, whether it is down (or was tapped since the last call).
pub fn keys_down(keys: impl Iterator<Item = i32>) -> Vec<bool> { let f = gl::in_front(); let alt = unsafe { GetAsyncKeyState(0x12) } < 0; /* Alt+Enter is the window's */ keys.map(|k| unsafe { GetAsyncKeyState(k) } as u16 & 0x8001 != 0 && f && !alt).collect() }

#[cfg(test)] mod tests {
    use super::*;
    #[test] fn xbox_by_position() { let p = xinput(&XState { buttons: 0x2000 | 0x300, rt: 255, lx: 3000, ry: -32768, ..Default::default() }); assert_eq!(p.buttons, 1 << A | 1 << L | 1 << R | 1 << ZR); assert_eq!((p.l, p.r), ([0, 0], [0, -MAX])) }
    #[test] fn generic_pov() { let c = 32768; let j = |pov| joy(&Joy { x: c, y: c, z: c, r: c, pov, buttons: 0x30, ..Default::default() }).buttons; let lr = 1 << L | 1 << R; assert_eq!(j(65535), lr); assert_eq!(j(0), lr | 1 << UP); assert_eq!(j(31500), lr | 1 << UP | 1 << LEFT); assert_eq!(j(18000), lr | 1 << DOWN) }
}
