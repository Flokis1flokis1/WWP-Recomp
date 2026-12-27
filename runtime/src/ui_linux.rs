//! The launcher's bitmap on Linux: text by Pango and Cairo, pictures by gdk-pixbuf. Every desktop has them.
use super::{Align, R};
use crate::sys::library;
use std::{ffi::{c_char, c_int, c_void, CString}, os::unix::ffi::OsStrExt};
type P = *mut c_void;
library! { Cairo: "libcairo.so.2"; fn cairo_image_surface_create_for_data(*mut u32, c_int, c_int, c_int, c_int) -> P; fn cairo_create(P) -> P; fn cairo_move_to(P, f64, f64); fn cairo_set_source_rgb(P, f64, f64, f64); fn cairo_surface_flush(P); fn cairo_surface_mark_dirty(P); }
library! { Pango: "libpangocairo-1.0.so.0"; fn pango_cairo_create_layout(P) -> P; fn pango_cairo_show_layout(P, P);
    fn pango_font_description_new() -> P; fn pango_font_description_free(P); fn pango_font_description_set_family(P, *const c_char); fn pango_font_description_set_weight(P, c_int); fn pango_font_description_set_absolute_size(P, f64);
    fn pango_layout_set_text(P, *const c_char, c_int); fn pango_layout_set_font_description(P, P); fn pango_layout_set_width(P, c_int); fn pango_layout_set_ellipsize(P, c_int); fn pango_layout_set_wrap(P, c_int); fn pango_layout_set_single_paragraph_mode(P, c_int); fn pango_layout_get_pixel_size(P, *mut c_int, *mut c_int); }
library! { Pixbuf: "libgdk_pixbuf-2.0.so.0"; fn gdk_pixbuf_new_from_file_at_scale(*const c_char, c_int, c_int, c_int, usize) -> P; fn gdk_pixbuf_get_pixels(P) -> *const u8; fn gdk_pixbuf_get_rowstride(P) -> c_int; fn gdk_pixbuf_get_n_channels(P) -> c_int; fn gdk_pixbuf_get_width(P) -> c_int; fn gdk_pixbuf_get_height(P) -> c_int; }
/// The first one installed is used. The layout was made for Segoe UI; these are close to it.
const FONTS: &std::ffi::CStr = c"Segoe UI,Selawik,Open Sans,Noto Sans,Inter,Cantarell,Ubuntu,Liberation Sans,DejaVu Sans,sans-serif";
struct Text { cairo: &'static Cairo, pango: &'static Pango, surface: P, cr: P, layout: P }
pub struct Canvas { k: f32, w: i32, h: i32, bits: Vec<u32>, text: Option<Text> }
impl Canvas {
    pub unsafe fn new(w: i32, h: i32, k: f32) -> Canvas {
        let mut bits = vec![0u32; (w * h) as usize]; let mut open = || -> Result<Text, String> { let (cairo, pango) = (Cairo::get()?, Pango::get()?); let surface = (cairo.cairo_image_surface_create_for_data)(bits.as_mut_ptr(), 1 /* RGB */, w, h, w * 4); let cr = (cairo.cairo_create)(surface); Ok(Text { cairo, pango, surface, cr, layout: (pango.pango_cairo_create_layout)(cr) }) };
        let text = open().map_err(|e| eprintln!("error: no text can be shown: {e}")).ok(); Canvas { k, w, h, bits, text }
    }
    /// The pixels, after everything that was drawn.
    pub fn px(&self) -> *mut u32 { if let Some(t) = &self.text { unsafe { (t.cairo.cairo_surface_flush)(t.surface) } } self.bits.as_ptr() as *mut u32 }
    pub fn size(&self) -> (i32, i32) { (self.w, self.h) }
    /// Prepares a layout without limits; returns its size in pixels.
    unsafe fn set(&self, t: &Text, s: &str, size: f32, bold: bool) -> (i32, i32) {
        let p = t.pango; let d = (p.pango_font_description_new)(); (p.pango_font_description_set_family)(d, FONTS.as_ptr()); (p.pango_font_description_set_weight)(d, if bold { 600 } else { 400 }); (p.pango_font_description_set_absolute_size)(d, (size * self.k) as f64 * 1024.0);
        (p.pango_layout_set_font_description)(t.layout, d); (p.pango_font_description_free)(d); (p.pango_layout_set_width)(t.layout, -1); (p.pango_layout_set_text)(t.layout, s.as_ptr() as _, s.len() as c_int); let (mut w, mut h) = (0, 0); (p.pango_layout_get_pixel_size)(t.layout, &mut w, &mut h); (w, h)
    }
    unsafe fn draw(&self, t: &Text, x: f32, y: f32, c: u32) { let f = |s: u32| (c >> s & 255) as f64 / 255.0; (t.cairo.cairo_surface_mark_dirty)(t.surface); (t.cairo.cairo_set_source_rgb)(t.cr, f(16), f(8), f(0)); (t.cairo.cairo_move_to)(t.cr, x.round() as f64, y.round() as f64); (t.pango.pango_cairo_show_layout)(t.cr, t.layout) }
    pub fn width(&mut self, s: &str, size: f32, bold: bool) -> f32 { let Some(t) = &self.text else { return 0.0 }; unsafe { (t.pango.pango_layout_set_single_paragraph_mode)(t.layout, 1); self.set(t, s, size, bold).0 as f32 / self.k } }
    /// One line, centred vertically in `r`. If it does not fit it is made a little smaller, and then cut with "...".
    pub fn line(&mut self, r: R, s: &str, size: f32, bold: bool, c: u32, al: Align) { let Some(t) = &self.text else { return }; let (p, k) = (t.pango, self.k); unsafe {
        (p.pango_layout_set_single_paragraph_mode)(t.layout, 1); let room = r.2 * k; let (mut w, mut h) = self.set(t, s, size, bold); if w as f32 > room && w > 0 { (w, h) = self.set(t, s, size * (room / w as f32 * 0.99).max(0.84), bold) }
        if w as f32 > room { (p.pango_layout_set_ellipsize)(t.layout, 3); (p.pango_layout_set_width)(t.layout, (room.max(1.0) * 1024.0) as c_int); w = room as i32 }
        let x = r.0 * k + match al { Align::Left => 0.0, Align::Center => (room - w as f32) / 2.0, Align::Right => room - w as f32 }; self.draw(t, x, r.1 * k + (r.3 * k - h as f32) / 2.0, c); (p.pango_layout_set_ellipsize)(t.layout, 0) } }
    /// Paragraph from the top of `r`; returns its height.
    pub fn para(&mut self, r: R, s: &str, size: f32, c: u32) -> f32 { let Some(t) = &self.text else { return 0.0 }; let p = t.pango; unsafe {
        let (mut h, mut z) = (0, size); (p.pango_layout_set_single_paragraph_mode)(t.layout, 0); (p.pango_layout_set_wrap)(t.layout, 2);
        for _ in 0..4 { self.set(t, s, z, false); (p.pango_layout_set_width)(t.layout, (r.2 * self.k * 1024.0) as c_int); let mut w = 0; (p.pango_layout_get_pixel_size)(t.layout, &mut w, &mut h); if h as f32 <= r.3 * self.k { break } z *= 0.95 }
        self.draw(t, r.0 * self.k, r.1 * self.k, c); h as f32 / self.k } }
    pub unsafe fn picture(&mut self, r: R, p: &std::path::Path) -> Option<()> {
        let g = Pixbuf::get().ok()?; let k = self.k; let (x, y, w, h) = ((r.0 * k) as i32, (r.1 * k) as i32, (r.2 * k) as i32, (r.3 * k) as i32); let n = CString::new(p.as_os_str().as_bytes()).ok()?; let b = (g.gdk_pixbuf_new_from_file_at_scale)(n.as_ptr(), w, h, 0, 0); if b.is_null() { return None }
        let (d, step, ch, bw, bh) = ((g.gdk_pixbuf_get_pixels)(b), (g.gdk_pixbuf_get_rowstride)(b) as usize, (g.gdk_pixbuf_get_n_channels)(b) as usize, (g.gdk_pixbuf_get_width)(b), (g.gdk_pixbuf_get_height)(b)); let to = self.px();
        for j in 0..h.min(bh).min(self.h - y) { for i in 0..w.min(bw).min(self.w - x) { let s = d.add(j as usize * step + i as usize * ch); *to.add(((y + j) * self.w + x + i) as usize) = 0xff00_0000 | (*s as u32) << 16 | (*s.add(1) as u32) << 8 | *s.add(2) as u32 } } Some(())
    }
}
