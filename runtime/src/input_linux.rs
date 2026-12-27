//! Gamepads (evdev: /dev/input/event*) and keyboard (X11) on Linux. A thread per device waits for its events, so nothing is polled.
//! Joy-Cons come through the kernel's own driver (hid-nintendo), one device per half; everything connected is joined into one controller.
use super::*;
use crate::x11;
use std::{collections::HashMap, ffi::{c_int, c_ulong}, fs::File, io::Read, os::{fd::AsRawFd, unix::fs::MetadataExt}, path::{Path, PathBuf}, sync::atomic::AtomicU8};
extern "C" { fn ioctl(fd: c_int, r: c_ulong, ...) -> c_int; }
/// EVIOCG* request that reads `n` bytes.
fn request(nr: u32, n: usize) -> c_ulong { (2 << 30 | (n as u32) << 16 | 0x45 << 8 | nr) as c_ulong }

/// What a device has pressed. Axes: value, lowest, highest.
struct Dev { vendor: u16, product: u16, keys: [u8; 96], abs: HashMap<u16, [i32; 3]> }
impl Default for Dev { fn default() -> Dev { Dev { vendor: 0, product: 0, keys: [0; 96], abs: HashMap::new() } } }
const LEFT_CON: u16 = 0x2006; const RIGHT_CON: u16 = 0x2007;
impl Dev {
    fn down(&self, k: u16) -> bool { self.keys[k as usize / 8] >> (k % 8) & 1 != 0 }
    fn set(&mut self, k: u16, on: bool) { if let Some(b) = self.keys.get_mut(k as usize / 8) { let m = 1 << (k % 8); if on { *b |= m } else { *b &= !m } } }
    /// Position of an axis, from 0 to 1.
    fn at(&self, a: u16) -> Option<f32> { self.abs.get(&a).filter(|v| v[2] > v[1]).map(|v| (v[0] - v[1]) as f32 / (v[2] - v[1]) as f32) }
    fn stick(&self, x: u16, y: u16) -> [i32; 2] { let c = |a| self.at(a).map_or(0, |v| (v * 65535.0) as i32 - 32768); super::stick(c(x), -c(y)) }
    fn pad(&self) -> Pad {
        let nintendo = self.vendor == 0x057e;
        // 0x133 is "north" and 0x134 "west" for Sony and Nintendo; the Xbox drivers, and the pads that imitate them, use them for the letters X (left) and Y (top).
        let (n133, n134) = if nintendo || self.vendor == 0x054c { (X, Y) } else { (Y, X) };
        let mut b = 0; let mut on = |k: u16, n: u32| if self.down(k) { b |= 1u64 << n };
        for (k, n) in [(0x130, B), (0x131, A), (0x133, n133), (0x134, n134), (0x13a, MINUS), (0x13b, PLUS), (0x13d, LS), (0x13e, RS), (0x220, UP), (0x221, DOWN), (0x222, LEFT), (0x223, RIGHT)] { on(k, n) }
        // The SL and SR of a Joy-Con arrive as the shoulder buttons of the other half.
        if !(nintendo && self.product == RIGHT_CON) { on(0x136, L); on(0x138, ZL) } if !(nintendo && self.product == LEFT_CON) { on(0x137, R); on(0x139, ZR) }
        // Old pads without names for their buttons: PlayStation order.
        for (i, n) in [Y, B, A, X, L, R, ZL, ZR, MINUS, PLUS, LS, RS].into_iter().enumerate() { on(0x120 + i as u16, n) }
        // Triggers are on Z and RZ, except when those are the right stick.
        let plain = self.abs.contains_key(&3) && self.abs.contains_key(&4); let (r, t) = if plain { ((3, 4), (2, 5)) } else { ((2, 5), (10, 9)) }; let pulled = |a| self.at(a).is_some_and(|v| v > 0.24); if pulled(t.0) { b |= 1 << ZL } if pulled(t.1) { b |= 1 << ZR }
        for (a, low, high) in [(16, LEFT, RIGHT), (17, UP, DOWN)] { match self.abs.get(&a).map_or(0, |v| v[0].signum()) { -1 => b |= 1 << low, 1 => b |= 1 << high, _ => {} } }
        let p = Pad { buttons: b, l: self.stick(0, 1), r: self.stick(r.0, r.1) }; if nintendo { p } else { by_letter(p) }
    }
    /// The whole state, at the start and when events were lost.
    unsafe fn read(&mut self, fd: c_int) { let mut k = [0u8; 96]; if ioctl(fd, request(0x18, 96), k.as_mut_ptr()) >= 0 { self.keys = k } let mut have = [0u8; 8]; ioctl(fd, request(0x20 + 3, 8), have.as_mut_ptr()); for a in (0..0x28u16).filter(|a| have[*a as usize / 8] >> (a % 8) & 1 != 0) { let mut v = [0i32; 6]; if ioctl(fd, request(0x40 + a as u32, 24), v.as_mut_ptr()) >= 0 { self.abs.insert(a, [v[0], v[1], v[2]]); } } }
    unsafe fn open(f: &File) -> Option<Dev> {
        let fd = f.as_raw_fd(); let mut has = [0u8; 96]; if ioctl(fd, request(0x20 + 1, 96), has.as_mut_ptr()) < 0 { return None } let h = |k: u16| has[k as usize / 8] >> (k % 8) & 1 != 0;
        if !(h(0x130) || h(0x120) || h(0x220) && h(0x136)) || h(0x14a) /* touch screens and pads */ { return None }
        let mut id = [0u16; 4]; ioctl(fd, request(2, 8), id.as_mut_ptr()); let mut d = Dev { vendor: id[1], product: id[2], ..Default::default() }; d.read(fd); Some(d)
    }
}
/// Every device that is connected, by its path.
static PADS: Mutex<Vec<(PathBuf, Pad)>> = Mutex::new(vec![]);
pub fn pads() -> Pad { PADS.lock().unwrap().iter().fold(Pad::default(), |a, p| merge(a, p.1)) }
fn follow(path: &Path, mut f: File, mut d: Dev) {
    let mut name = [0u8; 80]; unsafe { ioctl(f.as_raw_fd(), request(6, 79), name.as_mut_ptr()); } log!("input: {} connected ({:04x}:{:04x})", String::from_utf8_lossy(&name).trim_end_matches('\0'), d.vendor, d.product);
    let mut b = [0u8; 24 * 64]; loop {
        let p = d.pad(); if let Some(x) = PADS.lock().unwrap().iter_mut().find(|x| x.0 == path) { x.1 = p }
        let n = match f.read(&mut b) { Ok(n) if n > 0 => n, Err(e) if e.kind() == std::io::ErrorKind::Interrupted => 0, _ => break };
        for e in b[..n].chunks_exact(24) { let (t, k, v) = (u16::from_le_bytes([e[16], e[17]]), u16::from_le_bytes([e[18], e[19]]), i32::from_le_bytes(e[20..24].try_into().unwrap())); match (t, k) { (1, _) => d.set(k, v != 0), (3, _) => if let Some(a) = d.abs.get_mut(&k) { a[0] = v }, (0, 3) => unsafe { d.read(f.as_raw_fd()) }, _ => {} } }
    }
    PADS.lock().unwrap().retain(|x| x.0 != path); log!("input: gamepad disconnected")
}
/// Looks for new devices every two seconds, so a pad may be turned on (or come back) at any time.
pub fn start_pads() {
    static ONCE: std::sync::Once = std::sync::Once::new(); ONCE.call_once(|| {
        std::thread::spawn(|| { let mut other: HashMap<PathBuf, (u64, i64)> = HashMap::new(); let mut refused = false; loop { // devices that are no gamepad are not opened again
            for p in std::fs::read_dir("/dev/input").into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("event"))) {
                let Ok(m) = p.metadata() else { continue }; let id = (m.ino(), m.ctime()); if other.get(&p) == Some(&id) || PADS.lock().unwrap().iter().any(|x| x.0 == p) { continue }
                let f = match File::open(&p) { Ok(f) => f, Err(_) => { refused = true; other.insert(p, id); continue } }; // the system changes the permissions, and the time, when it lets us in
                match unsafe { Dev::open(&f) } { Some(d) => { PADS.lock().unwrap().push((p.clone(), Pad::default())); std::thread::spawn(move || follow(&p, f, d)); } None => { other.insert(p, id); } }
            }
            if std::mem::take(&mut refused) && std::env::var_os("GC_PADLOG").is_some() { log!("input: some devices of /dev/input cannot be read by this user") }
            std::thread::sleep(Duration::from_secs(2)) } });
    });
}

pub fn start() { start_pads(); std::thread::spawn(|| if let Err(e) = unsafe { keyboard_events() } { log!("input: no keyboard: {e}") }); }

/// Per virtual key: 1 = down, 2 = pressed since the last call of `keys_down`.
static KEYS: [AtomicU8; 256] = [const { AtomicU8::new(0) }; 256];
/// Its own connection: a key counts the moment it is pressed, not when the video thread looks at its window.
unsafe fn keyboard_events() -> Result<(), String> {
    let w = loop { let w = gl::id(); if w != 0 { break w } std::thread::sleep(Duration::from_millis(20)) }; let d = x11::Display::open()?;
    (d.x.XkbSetDetectableAutoRepeat)(d.d, 1, std::ptr::null_mut()); (d.x.XSelectInput)(d.d, w, 0x20_0003); let (mut f, mut r) = (0, 0); (d.x.XGetInputFocus)(d.d, &mut f, &mut r); gl::set_front(f == w);
    loop { let e = d.next(); match x11::kind(&e) {
        x11::KEY_PRESS => { let k = d.key(&e); if k != 0 && KEYS[k as usize].load(SeqCst) & 1 == 0 { KEYS[k as usize].store(3, SeqCst) } } x11::KEY_RELEASE => { KEYS[d.key(&e) as usize].fetch_and(2, SeqCst); }
        t @ (x11::FOCUS_IN | x11::FOCUS_OUT) if x11::field(&e, 44) != 5 /* only the pointer */ => { gl::set_front(t == x11::FOCUS_IN); KEYS.iter().for_each(|k| k.store(0, SeqCst)) } _ => {} } }
}
/// For each key, whether it is down (or was tapped since the last call).
pub fn keys_down(keys: impl Iterator<Item = i32>) -> Vec<bool> { let alt = KEYS[0x12].load(SeqCst) & 1 != 0; /* Alt+Enter is the window's */ keys.map(|k| KEYS[k as usize].fetch_and(1, SeqCst) != 0 && !alt).collect() }

#[cfg(test)] mod tests {
    use super::*;
    fn dev(vendor: u16, product: u16, keys: &[u16], abs: &[(u16, [i32; 3])]) -> Pad { let mut d = Dev { vendor, product, abs: abs.iter().copied().collect(), ..Default::default() }; for k in keys { d.set(*k, true) } d.pad() }
    const S: [i32; 3] = [0, -32768, 32767];
    #[test] fn xbox() { let p = dev(0x045e, 0x028e, &[0x131, 0x134, 0x136], &[(0, [32767, -32768, 32767]), (1, S), (3, S), (4, [-32768, -32768, 32767]), (2, [255, 0, 255]), (5, [10, 0, 255]), (16, [-1, -1, 1]), (17, [1, -1, 1])]);
        assert_eq!(p.buttons, 1 << A | 1 << X | 1 << L | 1 << ZL | 1 << LEFT | 1 << DOWN); assert_eq!((p.l, p.r), ([MAX, 0], [0, MAX])) }
    #[test] fn bluetooth_xbox_has_the_stick_on_z() { let p = dev(0x045e, 0x02e0, &[], &[(0, S), (1, S), (2, [65535, 0, 65535]), (5, [32768, 0, 65535]), (9, [1023, 0, 1023]), (10, [0, 0, 1023])]); assert_eq!((p.buttons, p.r), (1 << ZR, [MAX, 0])) }
    #[test] fn joy_con_halves() { let l = dev(0x057e, 0x2006, &[0x136, 0x137, 0x138, 0x13a, 0x220], &[(0, S), (1, [-32767, -32767, 32767])]); assert_eq!(l.buttons, 1 << L | 1 << ZL | 1 << MINUS | 1 << UP); assert_eq!(l.l, [0, MAX]);
        let r = dev(0x057e, 0x2007, &[0x130, 0x133, 0x136, 0x137, 0x13b], &[(3, [32767, -32767, 32767]), (4, S)]); assert_eq!(r.buttons, 1 << B | 1 << X | 1 << R | 1 << PLUS); assert_eq!(r.r, [MAX, 0]) }
    #[test] fn requests() { assert_eq!(request(2, 8), 0x80084502); assert_eq!(request(0x40, 24), 0x80184540) }
}
