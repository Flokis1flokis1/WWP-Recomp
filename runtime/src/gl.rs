//! Window plus the OpenGL 4.5 entry points used by the renderer (no external crates).
#![allow(non_snake_case, non_upper_case_globals, dead_code)]
use std::ffi::c_void;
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
    0x10 => { crate::log!("window closed"); std::process::exit(0) } _ => DefWindowProcW(h, m, w, l) } }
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
        load()?; Ok(Window { hwnd, dc })
    }
    pub unsafe fn pump(&self) { let mut m = [0u64; 6]; while PeekMessageW(&mut m, 0, 0, 0, 1) != 0 { TranslateMessage(&m); DispatchMessageW(&m); } }
    pub unsafe fn size(&self) -> (i32, i32) { let mut r = [0; 4]; GetClientRect(self.hwnd, &mut r); (r[2], r[3]) }
    pub unsafe fn swap(&self) { SwapBuffers(self.dc); }
}
macro_rules! gl { ($($n:ident($($a:ident: $t:ty),*) $(-> $r:ty)?;)*) => {
    static mut P: [usize; { let mut n = 0; $( let _ = stringify!($n); n += 1; )* n }] = [0; { let mut n = 0; $( let _ = stringify!($n); n += 1; )* n }];
    #[allow(non_camel_case_types)] #[repr(usize)] enum I { $($n),* }
    unsafe fn load() -> Result<(), String> { let gl = GetModuleHandleA(b"opengl32.dll\0".as_ptr());
        $( { let n = concat!("gl", stringify!($n), "\0").as_ptr(); let mut p = wglGetProcAddress(n); if p <= 3 || p == usize::MAX { p = GetProcAddress(gl, n) } if p == 0 { return Err(concat!("falta gl", stringify!($n)).into()) } P[I::$n as usize] = p; } )* Ok(()) }
    $( pub unsafe fn $n($($a: $t),*) $(-> $r)? { let f: unsafe extern "system" fn($($t),*) $(-> $r)? = std::mem::transmute(P[I::$n as usize]); f($($a),*) } )*
} }
gl! {
    GenTextures(n: i32, t: *mut u32); TextureView(t: u32, k: u32, o: u32, f: u32, l: u32, n: u32, a: u32, m: u32); TextureStorage3D(x: u32, l: i32, f: u32, w: i32, h: i32, d: i32); TextureSubImage3D(x: u32, l: i32, a: i32, b: i32, c: i32, w: i32, h: i32, d: i32, f: u32, t: u32, p: *const c_void); CompressedTextureSubImage3D(x: u32, l: i32, a: i32, b: i32, c: i32, w: i32, h: i32, d: i32, f: u32, n: i32, p: *const c_void);
    CopyImageSubData(a: u32, b: u32, l: i32, x: i32, y: i32, z: i32, c: u32, d: u32, m: i32, e: i32, f: i32, g: i32, w: i32, h: i32, i: i32);
    ClipControl(o: u32, d: u32);
    GetString(n: u32) -> *const i8; GetError() -> u32; Enable(c: u32); Disable(c: u32); Clear(m: u32); Viewport(x: i32, y: i32, w: i32, h: i32); Flush(); Finish();
    ViewportArrayv(f: u32, n: i32, v: *const f32); ScissorArrayv(f: u32, n: i32, v: *const i32); DepthRangef(a: f32, b: f32); PixelStorei(p: u32, v: i32); ReadPixels(x: i32, y: i32, w: i32, h: i32, f: u32, t: u32, p: *mut c_void);
    CreateShader(t: u32) -> u32; ShaderSource(s: u32, n: i32, p: *const *const u8, l: *const i32); CompileShader(s: u32); GetShaderiv(s: u32, p: u32, v: *mut i32); GetShaderInfoLog(s: u32, n: i32, l: *mut i32, p: *mut u8); DeleteShader(s: u32);
    CreateProgram() -> u32; AttachShader(p: u32, s: u32); LinkProgram(p: u32); GetProgramiv(p: u32, q: u32, v: *mut i32); GetProgramInfoLog(p: u32, n: i32, l: *mut i32, s: *mut u8); UseProgram(p: u32);
    CreateBuffers(n: i32, b: *mut u32); NamedBufferStorage(b: u32, n: isize, d: *const c_void, f: u32); MapNamedBufferRange(b: u32, o: isize, n: isize, f: u32) -> *mut u8; BindBufferRange(t: u32, i: u32, b: u32, o: isize, n: isize); BindBuffer(t: u32, b: u32);
    CreateVertexArrays(n: i32, a: *mut u32); BindVertexArray(a: u32); EnableVertexAttribArray(i: u32); DisableVertexAttribArray(i: u32); VertexAttribFormat(i: u32, n: i32, t: u32, z: u8, o: u32); VertexAttribBinding(i: u32, b: u32); BindVertexBuffer(i: u32, b: u32, o: isize, s: i32); VertexBindingDivisor(i: u32, d: u32); VertexAttrib4f(i: u32, x: f32, y: f32, z: f32, w: f32);
    CreateTextures(t: u32, n: i32, x: *mut u32); TextureStorage2D(x: u32, l: i32, f: u32, w: i32, h: i32); TextureSubImage2D(x: u32, l: i32, a: i32, b: i32, w: i32, h: i32, f: u32, t: u32, p: *const c_void); CompressedTextureSubImage2D(x: u32, l: i32, a: i32, b: i32, w: i32, h: i32, f: u32, n: i32, p: *const c_void); TextureParameteri(x: u32, p: u32, v: i32); BindTextureUnit(u: u32, x: u32); DeleteTextures(n: i32, x: *const u32);
    CreateSamplers(n: i32, s: *mut u32); SamplerParameteri(s: u32, p: u32, v: i32); BindSampler(u: u32, s: u32);
    CreateFramebuffers(n: i32, f: *mut u32); NamedFramebufferTexture(f: u32, a: u32, t: u32, l: i32); NamedFramebufferDrawBuffers(f: u32, n: i32, b: *const u32); BindFramebuffer(t: u32, f: u32); CheckNamedFramebufferStatus(f: u32, t: u32) -> u32; BlitNamedFramebuffer(r: u32, d: u32, a: i32, b: i32, c: i32, e: i32, g: i32, h: i32, i: i32, j: i32, m: u32, f: u32); ClearNamedFramebufferfv(f: u32, b: u32, i: i32, v: *const f32); NamedFramebufferReadBuffer(f: u32, b: u32);
    ClearDepthf(d: f32); ClearStencil(s: i32); DepthMask(m: u8); DepthFunc(f: u32); StencilFuncSeparate(a: u32, f: u32, r: i32, m: u32); StencilOpSeparate(a: u32, x: u32, y: u32, z: u32); StencilMaskSeparate(a: u32, m: u32); ColorMaski(i: u32, r: u8, g: u8, b: u8, a: u8);
    Enablei(c: u32, i: u32); Disablei(c: u32, i: u32); BlendFuncSeparatei(i: u32, a: u32, b: u32, c: u32, d: u32); BlendEquationSeparatei(i: u32, a: u32, b: u32); BlendColor(r: f32, g: f32, b: f32, a: f32); CullFace(m: u32); FrontFace(m: u32); PolygonMode(f: u32, m: u32); PolygonOffset(a: f32, b: f32);
    DrawArraysInstancedBaseInstance(m: u32, f: i32, n: i32, c: i32, i: u32); DrawElementsInstancedBaseVertexBaseInstance(m: u32, n: i32, t: u32, p: usize, c: i32, b: i32, i: u32); FenceSync(c: u32, f: u32) -> usize; ClientWaitSync(s: usize, f: u32, t: u64) -> u32; DeleteSync(s: usize); DebugMessageCallback(f: unsafe extern "system" fn(u32, u32, u32, u32, i32, *const i8, *const c_void), u: *const c_void);
}
