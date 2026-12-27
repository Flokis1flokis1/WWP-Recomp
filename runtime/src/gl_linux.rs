//! The game window on Linux: X11 (or XWayland) and GLX, with an OpenGL 4.5 context.
use crate::{log, sys::{self, library}, x11::{self, Display, Event, Id, VisualInfo, D}};
use std::{cell::Cell, ffi::{c_int, c_uint}, sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst}};
library! { Glx: "libGL.so.1", "libGL.so"; fn glXChooseFBConfig(D, c_int, *const c_int, *mut c_int) -> *const usize; fn glXGetVisualFromFBConfig(D, usize) -> *const VisualInfo; fn glXGetProcAddressARB(*const u8) -> usize; fn glXMakeCurrent(D, Id, usize) -> c_int; fn glXSwapBuffers(D, Id); fn glXQueryExtensionsString(D, c_int) -> *const std::ffi::c_char; }
static WINDOW: AtomicU64 = AtomicU64::new(0); static FRONT: AtomicBool = AtomicBool::new(false);
/// The window once it is open, or 0.
pub fn id() -> Id { WINDOW.load(SeqCst) }
/// Kept by the thread that reads the keyboard.
pub fn in_front() -> bool { FRONT.load(SeqCst) }
pub fn set_front(on: bool) { FRONT.store(on, SeqCst) }
pub struct Window { x: Display, glx: &'static Glx, id: Id, blank: Id, size: Cell<(i32, i32)>, full: Cell<bool>, held: Cell<bool> }
impl Window {
    pub unsafe fn open(w: i32, h: i32) -> Result<Window, String> {
        let x = Display::open()?; let glx = Glx::get()?; let (mut w, mut h) = (w, h); let ask = std::env::var("GC_WINDOW").unwrap_or_default(); if let Some((a, b)) = ask.split_once('x').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))) { (w, h) = (a, b) }
        let mut n = 0; let l = (glx.glXChooseFBConfig)(x.d, x.screen, [0x8012, 1, 0x8010, 1, 0x8011, 1, 0x22, 0x8002, 5, 1, 8, 8, 9, 8, 10, 8, 0].as_ptr(), &mut n); if l.is_null() || n == 0 { return Err("OpenGL is unavailable: the graphics driver offers no window format".into()) }
        // A window with 32 bits would be mixed with what is behind it.
        let all: Vec<(usize, VisualInfo)> = (0..n as usize).filter_map(|i| { let f = *l.add(i); let v = (glx.glXGetVisualFromFBConfig)(x.d, f); (!v.is_null()).then(|| (f, *v)) }).collect(); let Some((fb, v)) = all.iter().find(|v| v.1.depth == 24).or(all.first()).copied() else { return Err("OpenGL is unavailable: no window format fits this screen".into()) };
        let id = x.window(&v, w, h, "GROOVE COASTER WAI WAI PARTY!!!! - WWP Recomp", "gcrecomp", 0x2_0003); let full = ask == "full"; if full { let a = x.atom("_NET_WM_STATE_FULLSCREEN"); x.property(id, "_NET_WM_STATE", "ATOM", 32, &a as *const Id as _, 1) }
        let mk = address("glXCreateContextAttribsARB\0"); if mk == 0 { return Err("OpenGL 4.5 is unavailable: the driver has no modern OpenGL".into()) } let mk: unsafe extern "C" fn(D, usize, usize, c_int, *const c_int) -> usize = std::mem::transmute(mk);
        let ctx = mk(x.d, fb, 0, 1, [0x2091, 4, 0x2092, 5, 0x9126, 1, 0x2094, std::env::var_os("GC_GLDEBUG").is_some() as c_int, 0].as_ptr()); (x.x.XSync)(x.d, 0); if ctx == 0 { return Err("OpenGL 4.5 is unavailable".into()) }
        (x.x.XkbSetDetectableAutoRepeat)(x.d, 1, std::ptr::null_mut()); (x.x.XMapRaised)(x.d, id); let map = (x.x.XCreateBitmapFromData)(x.d, id, [0u8; 8].as_ptr(), 1, 1); let mut black = [0; 16]; let mut black2 = [0; 16]; let blank = (x.x.XCreatePixmapCursor)(x.d, map, map, &mut black, &mut black2, 0, 0);
        if (glx.glXMakeCurrent)(x.d, id, ctx) == 0 { return Err("OpenGL is unavailable in this window".into()) }
        let sync = std::env::var("GC_VSYNC").is_ok_and(|v| v == "1") as i32; let e = (glx.glXQueryExtensionsString)(x.d, x.screen); let e = if e.is_null() { String::new() } else { std::ffi::CStr::from_ptr(e).to_string_lossy().into_owned() }; let has = |n: &str| e.split(' ').any(|x| x == n);
        // Asking for the address is not enough: libGL answers even for functions the driver does not have.
        if has("GLX_EXT_swap_control") { let f: unsafe extern "C" fn(D, Id, c_int) = std::mem::transmute(address("glXSwapIntervalEXT\0")); f(x.d, id, sync) } else if has("GLX_MESA_swap_control") { let f: unsafe extern "C" fn(c_uint) -> c_int = std::mem::transmute(address("glXSwapIntervalMESA\0")); f(sync as c_uint); } else { log!("gl: vertical sync cannot be chosen with this driver") }
        super::load()?; let me = Window { x, glx, id, blank, size: Cell::new((w, h)), full: Cell::new(full), held: Cell::new(false) }; me.cursor(); (x.x.XFlush)(x.d); WINDOW.store(id, SeqCst); Ok(me)
    }
    unsafe fn cursor(&self) { if self.full.get() { (self.x.x.XDefineCursor)(self.x.d, self.id, self.blank); } else { (self.x.x.XUndefineCursor)(self.x.d, self.id); } }
    unsafe fn toggle(&self) { self.full.set(!self.full.get()); self.x.manager(self.id, "_NET_WM_STATE", [2 /* toggle */, self.x.atom("_NET_WM_STATE_FULLSCREEN"), 0, 1, 0]); self.cursor() }
    unsafe fn event(&self, e: &Event) { match x11::kind(e) {
        x11::KEY_PRESS => { let k = self.x.key(e); if k == 0x7A || k == 0x0D && x11::field(e, 80) & 8 != 0 /* Alt */ { if !self.held.replace(true) { self.toggle() } } }
        x11::KEY_RELEASE => if matches!(self.x.key(e), 0x7A | 0x0D) { self.held.set(false) },
        x11::CONFIGURE => self.size.set((x11::field(e, 56), x11::field(e, 60))),
        x11::DESTROY => { log!("window gone"); sys::quit(0) }
        x11::MESSAGE if self.x.closes(e) => { log!("window closed"); sys::quit(0) } _ => {} } }
    pub unsafe fn pump(&self) { while self.x.pending() { self.event(&self.x.next()) } }
    pub unsafe fn size(&self) -> (i32, i32) { self.size.get() }
    pub unsafe fn swap(&self) { (self.glx.glXSwapBuffers)(self.x.d, self.id) }
}
/// Address of an OpenGL function; `n` ends in a zero.
pub unsafe fn address(n: &str) -> usize { Glx::get().map_or(0, |g| (g.glXGetProcAddressARB)(n.as_ptr())) }

#[cfg(test)] mod tests {
    use super::*;
    use crate::{gl, input};
    use std::{process::Command, time::{Duration, Instant}};
    /// Needs a display, a window manager and xdotool: `cargo test -- --ignored`.
    #[test] #[ignore] fn window_keys_and_full_screen() { unsafe {
        let w = Window::open(640, 360).unwrap(); input::start(); let wait = |what: &str, f: &dyn Fn() -> bool| { let t = Instant::now(); while !f() { w.pump(); gl::ClearNamedFramebufferfv(0, 0x1800, 0, [0.2, 0.4, 0.6, 1.0].as_ptr()); w.swap(); std::thread::sleep(Duration::from_millis(5)); assert!(t.elapsed().as_secs() < 10, "{what}") } };
        wait("focus", &|| in_front()); assert_eq!(w.size(), (640, 360)); gl::ClearNamedFramebufferfv(0, 0x1800, 0, [0.2, 0.4, 0.6, 1.0].as_ptr()); let mut p = [0u8; 4]; gl::NamedFramebufferReadBuffer(0, 0x0405); gl::ReadPixels(10, 10, 1, 1, 0x1908, 0x1401, p.as_mut_ptr() as _); assert_eq!(p[..3], [51, 102, 153]);
        let key = |a: &[&str]| assert!(Command::new("xdotool").args(a).status().unwrap().success()); let has = |b: u32| move || input::state().1.buttons >> b & 1 != 0;
        key(&["keydown", "q"]); wait("q down", &has(input::L)); std::thread::sleep(Duration::from_millis(700)); wait("q still down while it repeats", &has(input::L)); key(&["keyup", "q"]); wait("q up", &|| !has(input::L)()); key(&["key", "Return"]); wait("a tap is not lost", &has(input::A)); key(&["keydown", "w"]); wait("stick", &|| input::state().1.l[1] == 32767); key(&["keyup", "w"]);
        key(&["key", "F11"]); wait("full screen", &|| w.size().0 > 1000); key(&["key", "alt+Return"]); wait("window again", &|| w.size() == (640, 360)); assert_eq!(gl::GetError(), 0);
    } }
    /// Needs a writable /dev/uinput and python3 with evdev.
    #[test] #[ignore] fn a_gamepad_that_comes_and_goes() {
        let mut p = Command::new("python3").args(["-c", "import evdev,time,os\nfrom evdev import ecodes as e,AbsInfo as A\ns=A(0,-32768,32767,16,128,0);t=A(0,0,255,0,0,0);h=A(0,-1,1,0,0,0)\nu=evdev.UInput({e.EV_KEY:[0x130,0x131,0x133,0x134,0x136,0x137],e.EV_ABS:[(0,s),(1,s),(2,t),(3,s),(4,s),(5,t),(16,h),(17,h)]},name='Test pad',vendor=0x45e,product=0x28e)\ntime.sleep(5)\nu.write(1,0x131,1);u.write(3,1,-32768);u.write(3,5,255);u.syn();time.sleep(3);os._exit(0)"]).spawn().unwrap();
        input::start_pads(); let wait = |what: &str, f: &dyn Fn(&input::Pad) -> bool| { let t = Instant::now(); while !f(&input::pads()) { std::thread::sleep(Duration::from_millis(2)); assert!(t.elapsed().as_secs() < 20, "{what}: {:?}", input::pads()) } };
        wait("pressed", &|p| p.buttons == 1 << input::A | 1 << input::ZR && p.l == [0, 32767]); p.wait().unwrap(); wait("gone", &|p| *p == input::Pad::default());
    }
}
