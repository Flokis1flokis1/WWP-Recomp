//! The part of Xlib that the game window, the keyboard and the launcher share. On Wayland it works through XWayland.
use crate::sys::{self, library};
use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void, CString};
pub type D = *mut c_void; pub type Id = c_ulong; pub type Event = [u64; 24];
library! { X: "libX11.so.6", "libX11.so";
    fn XInitThreads() -> c_int; fn XOpenDisplay(*const c_char) -> D; fn XDefaultScreen(D) -> c_int; fn XRootWindow(D, c_int) -> Id; fn XDisplayWidth(D, c_int) -> c_int; fn XDisplayHeight(D, c_int) -> c_int;
    fn XSetErrorHandler(unsafe extern "C" fn(D, *const u8) -> c_int) -> usize; fn XGetErrorText(D, c_int, *mut c_char, c_int) -> c_int;
    fn XMatchVisualInfo(D, c_int, c_int, c_int, *mut VisualInfo) -> c_int; fn XCreateColormap(D, Id, *mut c_void, c_int) -> Id; fn XCreateWindow(D, Id, c_int, c_int, c_uint, c_uint, c_uint, c_int, c_uint, *mut c_void, c_ulong, *const Attributes) -> Id;
    fn XMapRaised(D, Id) -> c_int; fn XWithdrawWindow(D, Id, c_int) -> c_int; fn XStoreName(D, Id, *const c_char) -> c_int; fn XSetClassHint(D, Id, *const [*const c_char; 2]) -> c_int; fn XSetWMNormalHints(D, Id, *const [i64; 10]) -> c_int;
    fn XInternAtom(D, *const c_char, c_int) -> Id; fn XSetWMProtocols(D, Id, *const Id, c_int) -> c_int; fn XChangeProperty(D, Id, Id, Id, c_int, c_int, *const c_void, c_int) -> c_int; fn XSendEvent(D, Id, c_int, c_long, *const Event) -> c_int;
    fn XSelectInput(D, Id, c_long) -> c_int; fn XPending(D) -> c_int; fn XNextEvent(D, *mut Event) -> c_int; fn XFilterEvent(*const Event, Id) -> c_int; fn XFlush(D) -> c_int; fn XSync(D, c_int) -> c_int; fn XConnectionNumber(D) -> c_int; fn XGetInputFocus(D, *mut Id, *mut c_int) -> c_int;
    fn XkbKeycodeToKeysym(D, u8, c_int, c_int) -> c_ulong; fn XkbSetDetectableAutoRepeat(D, c_int, *mut c_int) -> c_int; fn XLookupString(*mut Event, *mut u8, c_int, *mut c_ulong, *mut c_void) -> c_int;
    fn XSetLocaleModifiers(*const c_char) -> *const c_char; fn XOpenIM(D, usize, usize, usize) -> *mut c_void; fn XSetICFocus(*mut c_void); fn Xutf8LookupString(*mut c_void, *mut Event, *mut u8, c_int, *mut c_ulong, *mut c_int) -> c_int;
    fn XCreateBitmapFromData(D, Id, *const u8, c_uint, c_uint) -> Id; fn XCreatePixmapCursor(D, Id, Id, *mut [u8; 16], *mut [u8; 16], c_uint, c_uint) -> Id; fn XDefineCursor(D, Id, Id) -> c_int; fn XUndefineCursor(D, Id) -> c_int;
    fn XCreateGC(D, Id, c_ulong, usize) -> *mut c_void; fn XCreateImage(D, *mut c_void, c_uint, c_int, c_int, *const u32, c_uint, c_uint, c_int, c_int) -> *mut c_void; fn XPutImage(D, Id, *mut c_void, *mut c_void, c_int, c_int, c_int, c_int, c_uint, c_uint) -> c_int;
    fn XGetDefault(D, *const c_char, *const c_char) -> *const c_char;
}
#[repr(C)] #[derive(Clone, Copy)] pub struct VisualInfo { pub visual: *mut c_void, pub id: Id, pub screen: c_int, pub depth: c_int, rest: [u64; 5] }
impl Default for VisualInfo { fn default() -> Self { VisualInfo { visual: std::ptr::null_mut(), id: 0, screen: 0, depth: 0, rest: [0; 5] } } }
#[repr(C)] #[derive(Default)] pub struct Attributes { back: [u64; 4], gravity: [i32; 3], planes: u64, pixel: u64, save_under: i32, events: i64, mask: i64, override_: i32, colormap: Id, cursor: Id }

pub const KEY_PRESS: i32 = 2; pub const KEY_RELEASE: i32 = 3; pub const PRESS: i32 = 4; pub const RELEASE: i32 = 5; pub const MOTION: i32 = 6; pub const FOCUS_IN: i32 = 9; pub const FOCUS_OUT: i32 = 10; pub const EXPOSE: i32 = 12; pub const CONFIGURE: i32 = 22; pub const DESTROY: i32 = 17; pub const MESSAGE: i32 = 33;
/// 32-bit field at a byte offset of an event.
pub fn field(e: &Event, at: usize) -> i32 { (e[at / 8] >> (at % 8 * 8)) as i32 }
pub fn kind(e: &Event) -> i32 { field(e, 0) }
unsafe extern "C" fn complain(d: D, e: *const u8) -> c_int { let mut b = [0 as c_char; 128]; if let Ok(x) = X::get() { (x.XGetErrorText)(d, *e.add(32) as c_int, b.as_mut_ptr(), 128); } crate::log!("x11: {} (request {})", std::ffi::CStr::from_ptr(b.as_ptr()).to_string_lossy(), *e.add(33)); 0 }

/// One connection; every thread that talks to the server has its own.
#[derive(Clone, Copy)] pub struct Display { pub x: &'static X, pub d: D, pub screen: c_int, pub root: Id }
pub fn c(s: &str) -> CString { CString::new(s.replace('\0', "")).unwrap() }
impl Display {
    pub unsafe fn open() -> Result<Display, String> {
        let x = X::get()?; static ONCE: std::sync::Once = std::sync::Once::new(); ONCE.call_once(|| { (x.XInitThreads)(); (x.XSetErrorHandler)(complain); });
        let d = (x.XOpenDisplay)(std::ptr::null()); if d.is_null() { return Err("no graphical session was found (an X11 or XWayland display is needed)".into()) } let screen = (x.XDefaultScreen)(d); Ok(Display { x, d, screen, root: (x.XRootWindow)(d, screen) })
    }
    pub unsafe fn atom(&self, n: &str) -> Id { (self.x.XInternAtom)(self.d, c(n).as_ptr(), 0) }
    /// Not shown yet. `v`: a visual of 24 bits; a deeper one could make the window transparent.
    pub unsafe fn window(&self, v: &VisualInfo, w: i32, h: i32, title: &str, class: &str, events: i64) -> Id {
        let a = Attributes { events, colormap: (self.x.XCreateColormap)(self.d, self.root, v.visual, 0), ..Default::default() };
        let id = (self.x.XCreateWindow)(self.d, self.root, 0, 0, w as c_uint, h as c_uint, 0, v.depth, 1, v.visual, 0x280A, &a); let t = c(title); (self.x.XStoreName)(self.d, id, t.as_ptr());
        self.property(id, "_NET_WM_NAME", "UTF8_STRING", 8, title.as_ptr() as _, title.len()); let n = c(class); (self.x.XSetClassHint)(self.d, id, &[n.as_ptr(), n.as_ptr()]);
        (self.x.XSetWMProtocols)(self.d, id, &self.atom("WM_DELETE_WINDOW"), 1); let p = std::process::id() as u64; self.property(id, "_NET_WM_PID", "CARDINAL", 32, &p as *const u64 as _, 1);
        let icon = icon(); self.property(id, "_NET_WM_ICON", "CARDINAL", 32, icon.as_ptr() as _, icon.len()); id
    }
    pub unsafe fn property(&self, w: Id, name: &str, ty: &str, bits: i32, p: *const c_void, n: usize) { (self.x.XChangeProperty)(self.d, w, self.atom(name), self.atom(ty), bits, 0, p, n as c_int); }
    /// A request to the window manager about `w`.
    pub unsafe fn manager(&self, w: Id, name: &str, v: [u64; 5]) { let mut e: Event = [0; 24]; e[0] = MESSAGE as u64; e[4] = w; e[5] = self.atom(name); e[6] = 32; e[7..12].copy_from_slice(&v); (self.x.XSendEvent)(self.d, self.root, 0, 0x18_0000, &e); (self.x.XFlush)(self.d); }
    pub unsafe fn next(&self) -> Event { let mut e = [0; 24]; (self.x.XNextEvent)(self.d, &mut e); e }
    pub unsafe fn pending(&self) -> bool { (self.x.XPending)(self.d) > 0 }
    /// The window's close button.
    pub unsafe fn closes(&self, e: &Event) -> bool { kind(e) == MESSAGE && e[7] == self.atom("WM_DELETE_WINDOW") }
    /// Key of an event as a Windows virtual key, the numbering of the settings; 0 if it has none.
    pub unsafe fn key(&self, e: &Event) -> i32 { let k = field(e, 84); let v = virtual_key((self.x.XkbKeycodeToKeysym)(self.d, k as u8, 0, 0)); if v != 0 { v } else if (10..=19).contains(&k) { 0x30 + (k - 9) % 10 } else { 0 } }
}
/// 64 x 64, as _NET_WM_ICON wants it: sizes, then ARGB, top line first.
fn icon() -> Vec<u64> { let b = include_bytes!(concat!(env!("OUT_DIR"), "/icon.bin")); [64, 64].into_iter().chain(b.chunks(256).rev().flat_map(|l| l.chunks(4).map(|p| u32::from_le_bytes(p.try_into().unwrap()) as u64))).collect() }

/// X key symbols that are not letters or digits, their virtual key and the name shown.
const KEYS: &[(u32, i32, &str)] = &[(0xff0d, 0x0D, "Enter"), (0xff8d, 0x0D, ""), (0xff1b, 0x1B, "Esc"), (0xff08, 0x08, "Bksp"), (0xff09, 0x09, "Tab"), (0xfe20, 0x09, ""), (0x20, 0x20, "Space"), (0xffe1, 0x10, "Shift"), (0xffe2, 0x10, ""), (0xffe3, 0x11, "Ctrl"), (0xffe4, 0x11, ""), (0xffe9, 0x12, "Alt"), (0xffea, 0x12, ""), (0xfe03, 0x12, ""), (0xffeb, 0x5B, "Super"), (0xffec, 0x5C, "Right Super"), (0xff67, 0x5D, "Menu"),
    (0xff50, 0x24, "Home"), (0xff51, 0x25, "Left"), (0xff52, 0x26, "Up"), (0xff53, 0x27, "Right"), (0xff54, 0x28, "Down"), (0xff55, 0x21, "Page Up"), (0xff56, 0x22, "Page Down"), (0xff57, 0x23, "End"), (0xff63, 0x2D, "Insert"), (0xffff, 0x2E, "Delete"), (0xffe5, 0x14, "Caps Lock"), (0xff13, 0x13, "Pause"), (0xff14, 0x91, "Scroll Lock"), (0xff7f, 0x90, "Num Lock"), (0xff61, 0x2C, "Print Screen"),
    (0xff9e, 0x60, "Num 0"), (0xff9c, 0x61, "Num 1"), (0xff99, 0x62, "Num 2"), (0xff9b, 0x63, "Num 3"), (0xff96, 0x64, "Num 4"), (0xff9d, 0x65, "Num 5"), (0xff98, 0x66, "Num 6"), (0xff95, 0x67, "Num 7"), (0xff97, 0x68, "Num 8"), (0xff9a, 0x69, "Num 9"), (0xffaa, 0x6A, "Num *"), (0xffab, 0x6B, "Num +"), (0xffad, 0x6D, "Num -"), (0xff9f, 0x6E, "Num ."), (0xffae, 0x6E, ""), (0xffac, 0x6E, ""), (0xffaf, 0x6F, "Num /"),
    (0x3b, 0xBA, ";"), (0x3d, 0xBB, "="), (0x2c, 0xBC, ","), (0x2d, 0xBD, "-"), (0x2e, 0xBE, "."), (0x2f, 0xBF, "/"), (0x60, 0xC0, "`"), (0xe7, 0xC1, "\u{c7}"), (0x5b, 0xDB, "["), (0x5c, 0xDC, "\\"), (0x5d, 0xDD, "]"), (0x27, 0xDE, "'"), (0x3c, 0xE2, "<"), (0xfe53, 0xE3, "~"), (0xfe51, 0xE4, "\u{b4}")];
fn virtual_key(s: u64) -> i32 { let s = s as u32; match s { 0x61..=0x7a => s as i32 - 0x20, 0x41..=0x5a | 0x30..=0x39 => s as i32, 0xffb0..=0xffb9 => s as i32 - 0xffb0 + 0x60, 0xffbe..=0xffd5 => s as i32 - 0xffbe + 0x70, _ => KEYS.iter().find(|k| k.0 == s).map_or(0, |k| k.1) } }
pub fn key_name(v: i32) -> String { match v { 0x30..=0x39 | 0x41..=0x5a => (v as u8 as char).to_string(), 0x70..=0x87 => format!("F{}", v - 0x6f), _ => KEYS.iter().find(|k| k.1 == v && !k.2.is_empty()).map_or(format!("Key {v:02X}"), |k| k.2.into()) } }

/// Function with a variable number of arguments, which `library!` cannot describe.
pub unsafe fn input_context(d: &Display, w: Id) -> Option<*mut c_void> {
    extern "C" { fn setlocale(c: c_int, l: *const c_char) -> *const c_char; } setlocale(0, c"".as_ptr()); (d.x.XSetLocaleModifiers)(c"".as_ptr()); let im = (d.x.XOpenIM)(d.d, 0, 0, 0); if im.is_null() { return None }
    let f = sys::symbol(sys::open_library(&["libX11.so.6", "libX11.so"]).ok()?, "XCreateIC")?; let f: unsafe extern "C" fn(*mut c_void, ...) -> *mut c_void = std::mem::transmute(f);
    let ic = f(im, c"inputStyle".as_ptr(), 0x408u64, c"clientWindow".as_ptr(), w, c"focusWindow".as_ptr(), w, 0usize); if ic.is_null() { return None } (d.x.XSetICFocus)(ic); Some(ic)
}

#[cfg(test)] mod tests {
    use super::*;
    #[test] fn sizes() { assert_eq!((size_of::<Attributes>(), size_of::<VisualInfo>(), std::mem::offset_of!(Attributes, events), std::mem::offset_of!(Attributes, colormap)), (112, 64, 72, 96)); let i = icon(); assert_eq!(i.len(), 2 + 64 * 64); assert!(i[2 + 32 * 64 + 32] >> 24 == 255 && i[2] >> 24 == 0) }
    #[test] fn keys_of_the_default_map_exist() { for (k, _) in crate::input::default_map() { assert!(!key_name(k).starts_with("Key "), "{k:x}"); } assert_eq!((virtual_key(0x71), virtual_key(0xff0d), virtual_key(0xffc8), key_name(0x7A)), (0x51, 0x0D, 0x7A, "F11".into())) }
}
