//! A small immediate-mode interface for the launcher: shapes are drawn into a bitmap here, text and pictures by the system (`ui_win.rs`, `ui_linux.rs`).
#[cfg_attr(windows, path = "ui_win.rs")] #[cfg_attr(not(windows), path = "ui_linux.rs")] pub mod canvas;
use canvas::Canvas;
#[derive(Clone, Copy, PartialEq, Debug)] pub struct R(pub f32, pub f32, pub f32, pub f32);
impl R { pub fn has(self, p: (f32, f32)) -> bool { p.0 >= self.0 && p.1 >= self.1 && p.0 < self.0 + self.2 && p.1 < self.1 + self.3 } }

// Colours, 0xAARRGGBB.
pub const BACK: u32 = 0xff0f1220; pub const SIDE: u32 = 0xff0a0c17; pub const CARD: u32 = 0xff191e33; pub const EDGE: u32 = 0xff2b3252; pub const TEXT: u32 = 0xfff2f4ff; pub const DIM: u32 = 0xffa3abcb;
pub const BLUE: u32 = 0xff2f7bf6; pub const PINK: u32 = 0xffe0468f; pub const GREEN: u32 = 0xff3ecf8e; pub const RED: u32 = 0xfff0616d; pub const YELLOW: u32 = 0xffffd246;
fn blend(a: u32, b: u32, t: f32) -> u32 { let f = |s: u32| { let (x, y) = ((a >> s & 255) as f32, (b >> s & 255) as f32); ((x + (y - x) * t + 0.5) as u32) << s }; f(24) | f(16) | f(8) | f(0) }

/// What happened since the last pass. Clicks count when the button goes down.
#[derive(Default)] pub struct Input { pub mouse: (f32, f32), pub click: bool, pub held: bool, pub text: String, pub key: Option<i32> }
pub struct Ui { pub k: f32, w: i32, h: i32, pub canvas: Canvas, pub io: Input, focus: Option<u32>, edit: String, drag: Option<u32>, /** A dialog is open: the page under it hears nothing. */ pub off: bool }
#[derive(Clone, Copy, PartialEq)] pub enum Style { Main, Plain, Danger, Side(bool) }
#[derive(Clone, Copy, PartialEq)] pub enum Align { Left, Center, Right }
impl Ui {
    /// `w` x `h` are in units of 1/96 inch; `k` pixels make one.
    pub unsafe fn new(w: f32, h: f32, k: f32) -> Ui {
        let (w, h) = ((w * k) as i32, (h * k) as i32); Ui { k, w, h, canvas: Canvas::new(w, h, k), io: Input::default(), focus: None, edit: String::new(), drag: None, off: false }
    }
    pub fn pixels(&self) -> (usize, usize, &[u32]) { unsafe { (self.w as usize, self.h as usize, std::slice::from_raw_parts(self.canvas.px(), (self.w * self.h) as usize)) } }
    /// Rounded rectangle, from colour `a` on the left to `b` on the right.
    pub fn grad(&mut self, r: R, rad: f32, a: u32, b: u32) { unsafe {
        let to = self.canvas.px(); let k = self.k; let (x, y, w, h, rad) = (r.0 * k, r.1 * k, r.2 * k, r.3 * k, rad * k); let (cx, cy, hx, hy) = (x + w / 2.0, y + h / 2.0, w / 2.0 - rad, h / 2.0 - rad); if w <= 0.0 || h <= 0.0 { return }
        for py in (y.floor() as i32).max(0)..((y + h).ceil() as i32).min(self.h) { for px in (x.floor() as i32).max(0)..((x + w).ceil() as i32).min(self.w) {
            let (fx, fy) = (px as f32 + 0.5, py as f32 + 0.5); let (qx, qy) = ((fx - cx).abs() - hx, (fy - cy).abs() - hy); let d = if qx > 0.0 && qy > 0.0 { (qx * qx + qy * qy).sqrt() } else { qx.max(qy) } - rad; let cover = (0.5 - d).clamp(0.0, 1.0); if cover == 0.0 { continue }
            let c = if a == b { a } else { blend(a, b, ((fx - x) / w).clamp(0.0, 1.0)) }; let p = to.add((py * self.w + px) as usize); *p = blend(*p, c | 0xff00_0000, cover * (c >> 24) as f32 / 255.0) } }
    } }
    pub fn rect(&mut self, r: R, rad: f32, c: u32) { self.grad(r, rad, c, c) }
    /// Filled shape with a thin border.
    pub fn frame(&mut self, r: R, rad: f32, fill: u32, edge: u32) { self.rect(r, rad, edge); self.rect(R(r.0 + 1.0, r.1 + 1.0, r.2 - 2.0, r.3 - 2.0), rad - 1.0, fill) }
    /// One line, centred vertically in `r` and cut with "..." if it does not fit.
    pub fn text(&mut self, r: R, s: &str, size: f32, bold: bool, c: u32, al: Align) { self.canvas.line(r, s, size, bold, c, al) }
    pub fn width(&mut self, s: &str, size: f32, bold: bool) -> f32 { self.canvas.width(s, size, bold) }
    /// Paragraph from the top of `r`; returns its height.
    pub fn para(&mut self, r: R, s: &str, size: f32, c: u32) -> f32 { self.canvas.para(r, s, size, c) }
    /// A JPEG or PNG file. Nothing appears if it cannot be read.
    pub unsafe fn picture(&mut self, r: R, p: &std::path::Path) -> Option<()> { self.canvas.picture(r, p) }
    /// A copy of part of the bitmap, to draw a picture only once.
    pub fn grab(&self, r: R) -> Vec<u32> { let (x, y, w, h) = self.area(r); let (sw, _, p) = self.pixels(); (0..h).flat_map(|j| p[(y + j) * sw + x..][..w].iter().copied()).collect() }
    pub fn stamp(&mut self, r: R, v: &[u32]) { let (x, y, w, h) = self.area(r); if v.len() != w * h { return } unsafe { let to = self.canvas.px(); for j in 0..h { std::ptr::copy_nonoverlapping(v[j * w..].as_ptr(), to.add((y + j) * self.w as usize + x), w) } } }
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
