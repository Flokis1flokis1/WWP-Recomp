//! The game window on Windows, with an OpenGL 4.5 context.
#![allow(non_snake_case)]
type W = usize;
#[repr(C)] struct WndClass { style: u32, proc_: unsafe extern "system" fn(W, u32, usize, isize) -> isize, a: i32, b: i32, inst: W, icon: W, cursor: W, brush: W, menu: *const u16, name: *const u16 }
#[repr(C)] struct Pfd { size: u16, ver: u16, flags: u32, ty: u8, color: u8, r: [u8; 13], depth: u8, stencil: u8, aux: u8, layer: u8, res: u8, m: [u32; 3] }
#[link(name = "user32")] extern "system" { fn RegisterClassW(c: *const WndClass) -> u16; fn CreateWindowExW(e: u32, c: *const u16, t: *const u16, s: u32, x: i32, y: i32, w: i32, h: i32, p: W, m: W, i: W, l: W) -> W; fn DefWindowProcW(h: W, m: u32, w: usize, l: isize) -> isize; fn GetDC(h: W) -> W; fn PeekMessageW(m: *mut [u64; 6], h: W, a: u32, b: u32, r: u32) -> i32; fn TranslateMessage(m: *const [u64; 6]) -> i32; fn DispatchMessageW(m: *const [u64; 6]) -> isize; fn AdjustWindowRect(r: *mut [i32; 4], s: u32, m: i32) -> i32; fn GetClientRect(h: W, r: *mut [i32; 4]) -> i32; fn LoadCursorW(i: W, n: usize) -> W; fn SetProcessDPIAware() -> i32; fn SetWindowLongW(h: W, i: i32, v: i32) -> i32; fn SetWindowPos(h: W, a: W, x: i32, y: i32, w: i32, c: i32, f: u32) -> i32; fn GetWindowRect(h: W, r: *mut [i32; 4]) -> i32; fn MonitorFromWindow(h: W, f: u32) -> W; fn GetMonitorInfoW(m: W, i: *mut [i32; 10]) -> i32; fn SetCursor(c: W) -> W; fn LoadIconW(i: W, n: usize) -> W; }
#[link(name = "gdi32")] extern "system" { fn ChoosePixelFormat(d: W, p: *const Pfd) -> i32; fn SetPixelFormat(d: W, f: i32, p: *const Pfd) -> i32; fn SwapBuffers(d: W) -> i32; }
#[link(name = "opengl32")] extern "system" { fn wglCreateContext(d: W) -> W; fn wglMakeCurrent(d: W, c: W) -> i32; fn wglGetProcAddress(n: *const u8) -> usize; fn wglDeleteContext(c: W) -> i32; }
#[link(name = "kernel32")] extern "system" { fn GetModuleHandleW(n: *const u16) -> W; fn GetModuleHandleA(n: *const u8) -> W; fn GetProcAddress(h: W, n: *const u8) -> usize; }

/// Window rectangle to go back to, or None while in a window.
static FULL: std::sync::Mutex<Option<[i32; 4]>> = std::sync::Mutex::new(None);
/// Borderless full screen on the window's monitor, and back.
unsafe fn toggle(h: W) {
    let mut f = FULL.lock().unwrap(); let old = f.take();
    if let Some(r) = old { drop(f); SetWindowLongW(h, -16, 0x10CF0000); SetWindowPos(h, 0, r[0], r[1], r[2] - r[0], r[3] - r[1], 0x24); return }
    let (mut r, mut i) = ([0; 4], [40, 0, 0, 0, 0, 0, 0, 0, 0, 0]); GetWindowRect(h, &mut r); if GetMonitorInfoW(MonitorFromWindow(h, 2), &mut i) == 0 { return }
    *f = Some(r); drop(f); SetWindowLongW(h, -16, 0x9000_0000u32 as i32); SetWindowPos(h, 0, i[1], i[2], i[3] - i[1], i[4] - i[2], 0x24);
}
unsafe extern "system" fn wndproc(h: W, m: u32, w: usize, l: isize) -> isize { match m {
    0x100 if w == 0x7A && l >> 30 & 1 == 0 => { toggle(h); 0 } // F11
    0x104 if w == 0x0D && l >> 30 & 1 == 0 => { toggle(h); 0 } // Alt+Enter
    0x106 if w == 0x0D => 0,
    0x20 if l & 0xffff == 1 && FULL.lock().unwrap().is_some() => { SetCursor(0); 1 }
    0x10 => { crate::log!("window closed"); crate::sys::quit(0) } _ => DefWindowProcW(h, m, w, l) } }
static HWND: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub fn hwnd() -> usize { HWND.load(std::sync::atomic::Ordering::SeqCst) }
#[link(name = "user32")] extern "system" { fn GetForegroundWindow() -> W; }
pub fn in_front() -> bool { let w = hwnd(); w != 0 && unsafe { GetForegroundWindow() } == w }
pub struct Window { hwnd: W, dc: W }
fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }
impl Window {
    pub unsafe fn open(w: i32, h: i32) -> Result<Window, String> {
        SetProcessDPIAware(); let inst = GetModuleHandleW(std::ptr::null()); let cls = wide("gcrecomp");
        RegisterClassW(&WndClass { style: 0x23, proc_: wndproc, a: 0, b: 0, inst, icon: LoadIconW(inst, 1), cursor: LoadCursorW(0, 32512), brush: 0, menu: std::ptr::null(), name: cls.as_ptr() });
        let (mut w, mut h) = (w, h); let ask = std::env::var("GC_WINDOW").unwrap_or_default();
        if let Some((a, b)) = ask.split_once('x').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))) { (w, h) = (a, b) } let mut r = [0, 0, w, h]; let st = 0x10CF0000; AdjustWindowRect(&mut r, st, 0);
        let hwnd = CreateWindowExW(0, cls.as_ptr(), wide("GROOVE COASTER WAI WAI PARTY!!!! - WWP Recomp").as_ptr(), st, i32::MIN, i32::MIN, r[2] - r[0], r[3] - r[1], 0, 0, inst, 0); if hwnd == 0 { return Err("CreateWindow failed".into()) }
        HWND.store(hwnd, std::sync::atomic::Ordering::SeqCst); let dc = GetDC(hwnd); let mut p: Pfd = std::mem::zeroed(); p.size = 40; p.ver = 1; p.flags = 0x25; p.color = 32; p.depth = 24; p.stencil = 8;
        SetPixelFormat(dc, ChoosePixelFormat(dc, &p), &p); let old = wglCreateContext(dc); wglMakeCurrent(dc, old);
        let f = wglGetProcAddress(b"wglCreateContextAttribsARB\0".as_ptr()); if f == 0 { return Err("the driver has no modern OpenGL".into()) }
        let mk: unsafe extern "system" fn(W, W, *const i32) -> W = std::mem::transmute(f);
        let c = mk(dc, 0, [0x2091, 4, 0x2092, 5, 0x9126, 1, 0x2094, if std::env::var_os("GC_GLDEBUG").is_some() { 1 } else { 0 }, 0].as_ptr()); if c == 0 { return Err("OpenGL 4.5 is unavailable".into()) }
        wglMakeCurrent(dc, c); wglDeleteContext(old);
        let si = wglGetProcAddress(b"wglSwapIntervalEXT\0".as_ptr()); if si != 0 { let g: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(si); g(std::env::var("GC_VSYNC").is_ok_and(|v| v == "1") as i32); }
        if ask == "full" { toggle(hwnd) }
        super::load()?; Ok(Window { hwnd, dc })
    }
    pub unsafe fn pump(&self) { let mut m = [0u64; 6]; while PeekMessageW(&mut m, 0, 0, 0, 1) != 0 { TranslateMessage(&m); DispatchMessageW(&m); } }
    pub unsafe fn size(&self) -> (i32, i32) { let mut r = [0; 4]; GetClientRect(self.hwnd, &mut r); (r[2], r[3]) }
    pub unsafe fn swap(&self) { SwapBuffers(self.dc); }
}
/// Address of an OpenGL function; `n` ends in a zero.
pub unsafe fn address(n: &str) -> usize { let p = wglGetProcAddress(n.as_ptr()); if p <= 3 || p == usize::MAX { GetProcAddress(GetModuleHandleA(b"opengl32.dll\0".as_ptr()), n.as_ptr()) } else { p } }
