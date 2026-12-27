//! The game window (`gl_win.rs`, `gl_linux.rs`) and the OpenGL 4.5 entry points used by the renderer (no external crates).
#![allow(non_snake_case, non_upper_case_globals, dead_code)]
use std::ffi::c_void;
#[cfg_attr(windows, path = "gl_win.rs")] #[cfg_attr(not(windows), path = "gl_linux.rs")] mod window;
pub use window::*;
macro_rules! gl { ($($n:ident($($a:ident: $t:ty),*) $(-> $r:ty)?;)*) => {
    static mut P: [usize; { let mut n = 0; $( let _ = stringify!($n); n += 1; )* n }] = [0; { let mut n = 0; $( let _ = stringify!($n); n += 1; )* n }];
    #[allow(non_camel_case_types)] #[repr(usize)] enum I { $($n),* }
    unsafe fn load() -> Result<(), String> {
        $( { let p = address(concat!("gl", stringify!($n), "\0")); if p == 0 { return Err(concat!("the driver is missing gl", stringify!($n)).into()) } P[I::$n as usize] = p; } )* Ok(()) }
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
