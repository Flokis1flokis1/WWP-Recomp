//! The launcher's bitmap on Windows: text by GDI, pictures by GDI+.
#![allow(non_snake_case)]
use super::{Align, R};
use std::{collections::HashMap, ptr::null};
type W = usize;
#[link(name = "gdi32")] extern "system" { fn CreateCompatibleDC(d: W) -> W; fn CreateDIBSection(d: W, i: *const [i32; 11], u: u32, b: *mut *mut u32, s: W, o: u32) -> W; fn SelectObject(d: W, o: W) -> W; fn DeleteObject(o: W) -> i32; fn GdiFlush() -> i32; fn SetTextColor(d: W, c: u32) -> u32; fn SetBkMode(d: W, m: i32) -> i32;
    fn CreateFontW(h: i32, w: i32, e: i32, o: i32, b: i32, i: u32, u: u32, s: u32, cs: u32, op: u32, cp: u32, q: u32, p: u32, n: *const u16) -> W; fn GetTextExtentPoint32W(d: W, s: *const u16, n: i32, z: *mut [i32; 2]) -> i32; fn BitBlt(d: W, x: i32, y: i32, w: i32, h: i32, s: W, a: i32, b: i32, r: u32) -> i32; }
#[link(name = "user32")] extern "system" { fn DrawTextW(d: W, s: *const u16, n: i32, r: *mut [i32; 4], f: u32) -> i32; }
#[link(name = "kernel32")] extern "system" { fn LoadLibraryA(n: *const u8) -> W; fn GetProcAddress(h: W, n: *const u8) -> W; }
pub fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }
pub struct Canvas { k: f32, w: i32, h: i32, px: *mut u32, dc: W, fonts: HashMap<(i32, bool), W> }
impl Canvas {
    pub unsafe fn new(w: i32, h: i32, k: f32) -> Canvas {
        let dc = CreateCompatibleDC(0); let mut px = std::ptr::null_mut(); let i = [40, w, -h, 1 | 32 << 16, 0, 0, 0, 0, 0, 0, 0]; let b = CreateDIBSection(dc, &i, 0, &mut px, 0, 0); SelectObject(dc, b); SetBkMode(dc, 1); Canvas { k, w, h, px, dc, fonts: HashMap::new() }
    }
    /// The pixels, after everything that was drawn.
    pub fn px(&self) -> *mut u32 { unsafe { GdiFlush(); } self.px }
    pub unsafe fn show(&self, dc: W) { GdiFlush(); BitBlt(dc, 0, 0, self.w, self.h, self.dc, 0, 0, 0x00CC0020); }
    unsafe fn font(&mut self, size: f32, bold: bool) { let h = (size * self.k).round() as i32; let f = *self.fonts.entry((h, bold)).or_insert_with(|| CreateFontW(-h, 0, 0, 0, if bold { 600 } else { 400 }, 0, 0, 0, 1, 0, 0, 5, 0, wide(if bold { "Segoe UI Semibold" } else { "Segoe UI" }).as_ptr())); SelectObject(self.dc, f); }
    pub fn width(&mut self, s: &str, size: f32, bold: bool) -> f32 { unsafe { self.font(size, bold); let t = wide(s); let mut z = [0; 2]; GetTextExtentPoint32W(self.dc, t.as_ptr(), t.len() as i32 - 1, &mut z); z[0] as f32 / self.k } }
    /// One line, centred vertically in `r` and cut with "..." if it does not fit.
    pub fn line(&mut self, r: R, s: &str, size: f32, bold: bool, c: u32, al: Align) { self.put(r, s, size, bold, c, 0x8824 | match al { Align::Left => 0, Align::Center => 1, Align::Right => 2 }); }
    /// Paragraph from the top of `r`; returns its height.
    pub fn para(&mut self, r: R, s: &str, size: f32, c: u32) -> f32 { self.put(r, s, size, false, c, 0x0810) }
    fn put(&mut self, r: R, s: &str, size: f32, bold: bool, c: u32, f: u32) -> f32 { unsafe { self.font(size, bold); SetTextColor(self.dc, (c & 255) << 16 | c & 0xff00 | c >> 16 & 255); let k = self.k; let mut q = [r.0 * k, r.1 * k, (r.0 + r.2) * k, (r.1 + r.3) * k].map(|v| v.round() as i32); let t = wide(s); DrawTextW(self.dc, t.as_ptr(), t.len() as i32 - 1, &mut q, f) as f32 / k } }
    /// A JPEG or PNG file, read by GDI+. Nothing appears if that fails.
    pub unsafe fn picture(&mut self, r: R, p: &std::path::Path) -> Option<()> {
        let h = LoadLibraryA(b"gdiplus.dll\0".as_ptr()); if h == 0 { return None } let f = |n: &[u8]| { let a = GetProcAddress(h, n.as_ptr()); (a != 0).then_some(a) };
        let start: unsafe extern "system" fn(*mut usize, *const [u64; 3], W) -> i32 = std::mem::transmute(f(b"GdiplusStartup\0")?); let open: unsafe extern "system" fn(*const u16, *mut W) -> i32 = std::mem::transmute(f(b"GdipCreateBitmapFromFile\0")?); let from: unsafe extern "system" fn(W, *mut W) -> i32 = std::mem::transmute(f(b"GdipCreateFromHDC\0")?);
        let mode: unsafe extern "system" fn(W, i32) -> i32 = std::mem::transmute(f(b"GdipSetInterpolationMode\0")?); let draw: unsafe extern "system" fn(W, W, i32, i32, i32, i32) -> i32 = std::mem::transmute(f(b"GdipDrawImageRectI\0")?); let free: unsafe extern "system" fn(W) -> i32 = std::mem::transmute(f(b"GdipDisposeImage\0")?); let end: unsafe extern "system" fn(W) -> i32 = std::mem::transmute(f(b"GdipDeleteGraphics\0")?);
        static ON: std::sync::Once = std::sync::Once::new(); ON.call_once(|| { let mut t = 0; start(&mut t, &[1, 0, 0], 0); });
        let (mut img, mut g) = (0, 0); if open(wide(&p.to_string_lossy()).as_ptr(), &mut img) != 0 { return None } let k = self.k; let ok = from(self.dc, &mut g) == 0; if ok { mode(g, 7); draw(g, img, (r.0 * k) as i32, (r.1 * k) as i32, (r.2 * k) as i32, (r.3 * k) as i32); end(g); } free(img); ok.then_some(())
    }
}
impl Drop for Canvas { fn drop(&mut self) { unsafe { for f in self.fonts.values() { DeleteObject(*f); } } } }

/// Lets the user choose a folder.
pub unsafe fn pick_folder(owner: W, title: &str) -> Option<std::path::PathBuf> {
    type P = *mut std::ffi::c_void; #[repr(C)] struct G(u32, u16, u16, [u8; 8]);
    #[link(name = "ole32")] extern "system" { fn CoInitializeEx(r: P, f: u32) -> i32; fn CoCreateInstance(c: *const G, o: P, x: u32, i: *const G, p: *mut P) -> i32; fn CoTaskMemFree(p: *const u16); }
    macro_rules! com { ($o:expr, $n:expr $(, $a:expr => $t:ty)*) => {{ let o: P = $o; let f: unsafe extern "system" fn(P $(, $t)*) -> i32 = std::mem::transmute(*(*(o as *const *const usize)).add($n)); f(o $(, $a)*) }} }
    CoInitializeEx(null::<u8>() as P, 2); let mut d: P = null::<u8>() as P;
    if CoCreateInstance(&G(0xDC1C5A9C, 0xE88A, 0x4DDE, [0xA5, 0xA1, 0x60, 0xF8, 0x2A, 0x20, 0xAE, 0xF7]), null::<u8>() as P, 1, &G(0xD57C7288, 0xD4AD, 0x4768, [0xBE, 0x02, 0x9D, 0x96, 0x95, 0x32, 0xD9, 0x60]), &mut d) < 0 { return None }
    com!(d, 9, 0x20 | 0x40 => u32); com!(d, 17, wide(title).as_ptr() => *const u16); let mut out = None;
    if com!(d, 3, owner => W) >= 0 { let mut i: P = null::<u8>() as P; if com!(d, 20, &mut i => *mut P) >= 0 { let mut s: *const u16 = null(); if com!(i, 5, 0x80058000 => u32, &mut s => *mut *const u16) >= 0 { let n = (0..).take_while(|k| *s.add(*k) != 0).count(); out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(s, n)).into()); CoTaskMemFree(s) } com!(i, 2); } }
    com!(d, 2); out
}
