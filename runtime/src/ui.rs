//! A small immediate-mode interface for the launcher: shapes are drawn into a bitmap here, text by Windows.
#![allow(non_snake_case)]
use std::{collections::HashMap, ptr::null};
type W = usize;
#[link(name = "gdi32")] extern "system" { fn CreateCompatibleDC(d: W) -> W; fn CreateDIBSection(d: W, i: *const [i32; 11], u: u32, b: *mut *mut u32, s: W, o: u32) -> W; fn SelectObject(d: W, o: W) -> W; fn DeleteObject(o: W) -> i32; fn GdiFlush() -> i32; fn SetTextColor(d: W, c: u32) -> u32; fn SetBkMode(d: W, m: i32) -> i32;
    fn CreateFontW(h: i32, w: i32, e: i32, o: i32, b: i32, i: u32, u: u32, s: u32, cs: u32, op: u32, cp: u32, q: u32, p: u32, n: *const u16) -> W; fn GetTextExtentPoint32W(d: W, s: *const u16, n: i32, z: *mut [i32; 2]) -> i32; fn BitBlt(d: W, x: i32, y: i32, w: i32, h: i32, s: W, a: i32, b: i32, r: u32) -> i32; }
#[link(name = "user32")] extern "system" { fn DrawTextW(d: W, s: *const u16, n: i32, r: *mut [i32; 4], f: u32) -> i32; }
#[link(name = "kernel32")] extern "system" { fn LoadLibraryA(n: *const u8) -> W; fn GetProcAddress(h: W, n: *const u8) -> W; }
pub fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }
#[derive(Clone, Copy, PartialEq, Debug)] pub struct R(pub f32, pub f32, pub f32, pub f32);
impl R { pub fn has(self, p: (f32, f32)) -> bool { p.0 >= self.0 && p.1 >= self.1 && p.0 < self.0 + self.2 && p.1 < self.1 + self.3 } }

// Colours, 0xAARRGGBB.
pub const BACK: u32 = 0xff0f1220; pub const SIDE: u32 = 0xff0a0c17; pub const CARD: u32 = 0xff191e33; pub const EDGE: u32 = 0xff2b3252; pub const TEXT: u32 = 0xfff2f4ff; pub const DIM: u32 = 0xffa3abcb;
pub const BLUE: u32 = 0xff2f7bf6; pub const PINK: u32 = 0xffe0468f; pub const GREEN: u32 = 0xff3ecf8e; pub const RED: u32 = 0xfff0616d; pub const YELLOW: u32 = 0xffffd246;
fn blend(a: u32, b: u32, t: f32) -> u32 { let f = |s: u32| { let (x, y) = ((a >> s & 255) as f32, (b >> s & 255) as f32); ((x + (y - x) * t + 0.5) as u32) << s }; f(24) | f(16) | f(8) | f(0) }

/// What happened since the last pass. Clicks count when the button goes down.
#[derive(Default)] pub struct Input { pub mouse: (f32, f32), pub click: bool, pub held: bool, pub text: String, pub key: Option<i32> }
pub struct Ui { pub k: f32, w: i32, h: i32, px: *mut u32, dc: W, fonts: HashMap<(i32, bool), W>, pub io: Input, focus: Option<u32>, edit: String, drag: Option<u32>, /** A dialog is open: the page under it hears nothing. */ pub off: bool }
#[derive(Clone, Copy, PartialEq)] pub enum Style { Main, Plain, Danger, Side(bool) }
#[derive(Clone, Copy, PartialEq)] pub enum Align { Left, Center, Right }
impl Ui {
    /// `w` x `h` are in units of 1/96 inch; `k` pixels make one.
    pub unsafe fn new(w: f32, h: f32, k: f32) -> Ui {
        let (w, h) = ((w * k) as i32, (h * k) as i32); let dc = CreateCompatibleDC(0); let mut px = std::ptr::null_mut(); let i = [40, w, -h, 1 | 32 << 16, 0, 0, 0, 0, 0, 0, 0]; let b = CreateDIBSection(dc, &i, 0, &mut px, 0, 0); SelectObject(dc, b); SetBkMode(dc, 1);
        Ui { k, w, h, px, dc, fonts: HashMap::new(), io: Input::default(), focus: None, edit: String::new(), drag: None, off: false }
    }
    pub unsafe fn show(&self, dc: W) { GdiFlush(); BitBlt(dc, 0, 0, self.w, self.h, self.dc, 0, 0, 0x00CC0020); }
    pub fn pixels(&self) -> (usize, usize, &[u32]) { unsafe { GdiFlush(); (self.w as usize, self.h as usize, std::slice::from_raw_parts(self.px, (self.w * self.h) as usize)) } }
    /// Rounded rectangle, from colour `a` on the left to `b` on the right.
    pub fn grad(&mut self, r: R, rad: f32, a: u32, b: u32) { unsafe {
        GdiFlush(); let k = self.k; let (x, y, w, h, rad) = (r.0 * k, r.1 * k, r.2 * k, r.3 * k, rad * k); let (cx, cy, hx, hy) = (x + w / 2.0, y + h / 2.0, w / 2.0 - rad, h / 2.0 - rad); if w <= 0.0 || h <= 0.0 { return }
        for py in (y.floor() as i32).max(0)..((y + h).ceil() as i32).min(self.h) { for px in (x.floor() as i32).max(0)..((x + w).ceil() as i32).min(self.w) {
            let (fx, fy) = (px as f32 + 0.5, py as f32 + 0.5); let (qx, qy) = ((fx - cx).abs() - hx, (fy - cy).abs() - hy); let d = if qx > 0.0 && qy > 0.0 { (qx * qx + qy * qy).sqrt() } else { qx.max(qy) } - rad; let cover = (0.5 - d).clamp(0.0, 1.0); if cover == 0.0 { continue }
            let c = if a == b { a } else { blend(a, b, ((fx - x) / w).clamp(0.0, 1.0)) }; let p = self.px.add((py * self.w + px) as usize); *p = blend(*p, c | 0xff00_0000, cover * (c >> 24) as f32 / 255.0) } }
    } }
    pub fn rect(&mut self, r: R, rad: f32, c: u32) { self.grad(r, rad, c, c) }
    /// Filled shape with a thin border.
    pub fn frame(&mut self, r: R, rad: f32, fill: u32, edge: u32) { self.rect(r, rad, edge); self.rect(R(r.0 + 1.0, r.1 + 1.0, r.2 - 2.0, r.3 - 2.0), rad - 1.0, fill) }
    unsafe fn font(&mut self, size: f32, bold: bool) { let h = (size * self.k).round() as i32; let f = *self.fonts.entry((h, bold)).or_insert_with(|| CreateFontW(-h, 0, 0, 0, if bold { 600 } else { 400 }, 0, 0, 0, 1, 0, 0, 5, 0, wide(if bold { "Segoe UI Semibold" } else { "Segoe UI" }).as_ptr())); SelectObject(self.dc, f); }
    pub fn width(&mut self, s: &str, size: f32, bold: bool) -> f32 { unsafe { self.font(size, bold); let t = wide(s); let mut z = [0; 2]; GetTextExtentPoint32W(self.dc, t.as_ptr(), t.len() as i32 - 1, &mut z); z[0] as f32 / self.k } }
    /// One line, centred vertically in `r` and cut with "..." if it does not fit.
    pub fn text(&mut self, r: R, s: &str, size: f32, bold: bool, c: u32, al: Align) { self.put(r, s, size, bold, c, 0x8824 | match al { Align::Left => 0, Align::Center => 1, Align::Right => 2 }); }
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
    /// A copy of part of the bitmap, to draw a picture only once.
    pub fn grab(&self, r: R) -> Vec<u32> { let (x, y, w, h) = self.area(r); let (sw, _, p) = self.pixels(); (0..h).flat_map(|j| p[(y + j) * sw + x..][..w].iter().copied()).collect() }
    pub fn stamp(&mut self, r: R, v: &[u32]) { let (x, y, w, h) = self.area(r); if v.len() != w * h { return } unsafe { GdiFlush(); for j in 0..h { std::ptr::copy_nonoverlapping(v[j * w..].as_ptr(), self.px.add((y + j) * self.w as usize + x), w) } } }
    fn area(&self, r: R) -> (usize, usize, usize, usize) { let k = self.k; ((r.0 * k) as usize, (r.1 * k) as usize, (r.2 * k) as usize, (r.3 * k) as usize) }

    pub fn over(&self, r: R) -> bool { !self.off && r.has(self.io.mouse) }
    pub fn clicked(&self, r: R) -> bool { self.io.click && self.over(r) }
    pub fn button(&mut self, r: R, s: &str, st: Style) -> bool {
        let hot = self.over(r); let lift = |c: u32| if hot { blend(c, 0xffffffff, 0.12) } else { c }; let size = if r.3 > 50.0 { 21.0 } else { 14.0 };
        match st { Style::Main => { self.grad(r, 10.0, lift(BLUE), lift(PINK)); self.text(r, s, size, true, 0xffffffff, Align::Center) } Style::Plain | Style::Danger => { self.frame(r, 8.0, lift(0xff232a47), lift(0xff3a4370)); self.text(R(r.0 + 6.0, r.1, r.2 - 12.0, r.3), s, size, true, if st == Style::Danger { RED } else { TEXT }, Align::Center) }
            Style::Side(on) => { if on { self.rect(r, 9.0, 0xff222a4a); self.grad(R(r.0, r.1 + 9.0, 4.0, r.3 - 18.0), 2.0, BLUE, PINK) } else if hot { self.rect(r, 9.0, 0xff151a2d) } self.text(R(r.0 + 20.0, r.1, r.2 - 24.0, r.3), s, 15.5, on, if on { TEXT } else { DIM }, Align::Left) } }
        self.clicked(r)
    }
    pub fn toggle(&mut self, r: R, on: bool) -> bool {
        let t = R(r.0 + r.2 - 50.0, r.1 + r.3 / 2.0 - 13.0, 50.0, 26.0); if on { self.grad(t, 13.0, BLUE, PINK) } else { self.frame(t, 13.0, 0xff232a47, if self.over(t) { DIM } else { 0xff3a4370 }) }
        self.rect(R(t.0 + if on { 27.0 } else { 4.0 }, t.1 + 4.0, 18.0, 18.0), 9.0, if on { 0xffffffff } else { DIM }); self.text(R(r.0, r.1, r.2 - 62.0, r.3), if on { "On" } else { "Off" }, 14.0, false, DIM, Align::Right); self.clicked(R(t.0 - 70.0, r.1, 120.0, r.3))
    }
    /// Value between two arrows; returns the new position.
    pub fn choice(&mut self, r: R, names: &[&str], at: usize) -> Option<usize> {
        self.frame(r, 8.0, 0xff232a47, 0xff3a4370); let n = names.len(); let (a, b) = (R(r.0, r.1, 36.0, r.3), R(r.0 + r.2 - 36.0, r.1, 36.0, r.3)); let mut out = None;
        for (q, s, step) in [(a, "\u{2039}", n.max(1) - 1), (b, "\u{203a}", 1)] { let c = if self.over(q) { TEXT } else { DIM }; self.text(R(q.0, q.1 - 2.0, q.2, q.3), s, 24.0, false, c, Align::Center); if n > 1 && self.clicked(q) { out = Some((at + step) % n) } }
        self.text(R(r.0 + 36.0, r.1, r.2 - 72.0, r.3), names.get(at).unwrap_or(&""), 14.0, true, TEXT, Align::Center); if out.is_none() && n > 1 && self.clicked(r) { out = Some((at + 1) % n) } out
    }
    /// 0 to 100, in steps of 5.
    pub fn slider(&mut self, id: u32, r: R, v: i32) -> Option<i32> {
        let bar = R(r.0, r.1 + r.3 / 2.0 - 3.0, r.2 - 58.0, 6.0); if self.io.click && self.over(R(r.0 - 8.0, r.1, r.2 - 40.0, r.3)) { self.drag = Some(id) } if !self.io.held { self.drag = None }
        let new = (self.drag == Some(id)).then(|| (((self.io.mouse.0 - bar.0) / bar.2).clamp(0.0, 1.0) * 20.0).round() as i32 * 5); let n = new.unwrap_or(v); let x = bar.2 * n as f32 / 100.0;
        self.rect(bar, 3.0, 0xff343c62); self.grad(R(bar.0, bar.1, x.max(6.0), 6.0), 3.0, BLUE, PINK); self.rect(R(bar.0 + x - 9.0, bar.1 - 6.0, 18.0, 18.0), 9.0, 0xffffffff); self.text(R(r.0, r.1, r.2, r.3), &format!("{n}%"), 14.0, true, TEXT, Align::Right); new.filter(|n| *n != v)
    }
    pub fn meter(&mut self, r: R, t: f32) { self.rect(r, r.3 / 2.0, 0xff343c62); if t > 0.0 { self.grad(R(r.0, r.1, (r.2 * t.min(1.0)).max(r.3), r.3), r.3 / 2.0, BLUE, PINK) } }
    /// Text box. Returns the text when it is finished: Enter, or a click elsewhere.
    pub fn field(&mut self, id: u32, r: R, v: &str, max: usize, digits: bool) -> Option<String> {
        let mine = self.focus == Some(id); let mut done = None;
        if self.clicked(r) && !mine { self.focus = Some(id); self.edit = v.into() } else if mine && !self.off {
            for c in std::mem::take(&mut self.io.text).chars() { match c { '\u{8}' => { self.edit.pop(); } '\r' => { done = Some(self.edit.clone()) } '\u{1b}' => { self.edit = v.into(); self.focus = None } c if !c.is_control() && self.edit.chars().count() < max && (!digits || c.is_ascii_digit()) => self.edit.push(c), _ => {} } }
            if self.io.click && !self.over(r) { done = Some(self.edit.clone()) } if done.is_some() { self.focus = None }
        }
        let on = self.focus == Some(id); self.frame(r, 8.0, 0xff10142a, if on { BLUE } else { 0xff3a4370 }); let s = if on { self.edit.clone() } else { done.clone().unwrap_or_else(|| v.into()) }; let w = self.width(&s, 15.0, true).min(r.2 - 30.0);
        self.text(R(r.0 + 12.0, r.1, r.2 - 24.0, r.3), &s, 15.0, true, TEXT, Align::Left); if on { self.rect(R(r.0 + 13.0 + w, r.1 + 9.0, 1.5, r.3 - 18.0), 0.0, TEXT) } done
    }
    /// What is being typed in the field, if it has the focus.
    pub fn typing(&self, id: u32) -> Option<&str> { (self.focus == Some(id)).then_some(&self.edit) }
    pub fn leave(&mut self) { self.focus = None; self.drag = None }
}
impl Drop for Ui { fn drop(&mut self) { unsafe { for f in self.fonts.values() { DeleteObject(*f); } } } }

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
