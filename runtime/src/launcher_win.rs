//! The launcher's window on Windows.
#![allow(non_snake_case)]
use super::*;
use crate::ui::canvas::{pick_folder, wide};
use std::os::windows::process::CommandExt;
type W = usize; const CLASS: &str = "wwprecomp";
#[repr(C)] struct WndClass { style: u32, proc_: unsafe extern "system" fn(W, u32, usize, isize) -> isize, a: i32, b: i32, inst: W, icon: W, cursor: W, brush: W, menu: *const u16, name: *const u16 }
#[link(name = "user32")] extern "system" { fn RegisterClassW(c: *const WndClass) -> u16; fn CreateWindowExW(e: u32, c: *const u16, t: *const u16, s: u32, x: i32, y: i32, w: i32, h: i32, p: W, m: W, i: W, l: W) -> W; fn DefWindowProcW(h: W, m: u32, w: usize, l: isize) -> isize; fn GetMessageW(m: *mut [u64; 6], h: W, a: u32, b: u32) -> i32; fn TranslateMessage(m: *const [u64; 6]) -> i32; fn DispatchMessageW(m: *const [u64; 6]) -> isize; fn PostQuitMessage(c: i32); fn AdjustWindowRect(r: *mut [i32; 4], s: u32, m: i32) -> i32; fn LoadCursorW(i: W, n: usize) -> W; fn LoadIconW(i: W, n: usize) -> W;
    fn GetDC(h: W) -> W; fn ReleaseDC(h: W, d: W) -> i32; fn ValidateRect(h: W, r: usize) -> i32; fn ShowWindow(h: W, c: i32) -> i32; fn SetForegroundWindow(h: W) -> i32; fn PostMessageW(h: W, m: u32, w: usize, l: isize) -> i32; fn SetTimer(h: W, i: usize, ms: u32, f: usize) -> usize; fn SetCapture(h: W) -> W; fn ReleaseCapture() -> i32; fn FindWindowW(c: *const u16, t: *const u16) -> W; fn MapVirtualKeyW(k: u32, t: u32) -> u32; fn GetKeyNameTextW(l: i32, s: *mut u16, n: i32) -> i32; fn GetSystemMetrics(i: i32) -> i32; }
#[link(name = "kernel32")] extern "system" { fn GetModuleHandleW(n: *const u16) -> W; }
#[link(name = "gdi32")] extern "system" { fn GetDeviceCaps(d: W, i: i32) -> i32; }

pub fn game_open() -> bool { unsafe { FindWindowW(wide("gcrecomp").as_ptr(), std::ptr::null()) != 0 } }
pub fn key_name(k: i32) -> String { unsafe { let s = MapVirtualKeyW(k as u32, 0); let ext = matches!(k, 0x21..=0x28 | 0x2D | 0x2E | 0x6F) as u32; let mut b = [0u16; 40]; let n = GetKeyNameTextW((s << 16 | ext << 24) as i32, b.as_mut_ptr(), 40); if n > 0 { String::from_utf16_lossy(&b[..n as usize]) } else { format!("Key {k:02X}") } } }
pub fn post(h: W, m: u32, w: usize) { unsafe { PostMessageW(h, m, w, 0); } }
pub fn hide(h: W) { unsafe { ShowWindow(h, 0); } }
pub fn show(h: W) { unsafe { ShowWindow(h, 5); SetForegroundWindow(h); } }
pub unsafe fn paint(h: W, ui: &Ui) { let d = GetDC(h); ui.canvas.show(d); ReleaseDC(h, d); }
pub fn open(p: &Path) -> std::io::Result<()> { Command::new(if p.is_dir() { "explorer" } else { "notepad" }).arg(p).spawn().map(|_| ()) }
/// In a console window of its own.
pub fn test_pads(_: &mut App) -> std::io::Result<()> { Command::new(std::env::current_exe()?).arg("--controllers").creation_flags(0x10).spawn().map(|_| ()) }
/// Asks for the game folder.
pub unsafe fn pick(h: W) { if let (Some(p), Some(a)) = (pick_folder(h, "Choose the folder with exefs and romfs"), app()) { a.game_folder(&p) } }
unsafe extern "system" fn wndproc(h: W, m: u32, w: usize, l: isize) -> isize {
    let at = |a: &mut App| a.ui.io.mouse = ((l as u16 as i16) as f32 / a.ui.k, ((l >> 16) as u16 as i16) as f32 / a.ui.k);
    match m {
        0x0F => { ValidateRect(h, 0); redraw(h) } 0x14 => return 1,
        0x200 => { if let Some(a) = app() { at(a) } redraw(h) } 0x201 | 0x203 => { SetCapture(h); if let Some(a) = app() { at(a); a.ui.io.click = true; a.ui.io.held = true } redraw(h) } 0x202 => { ReleaseCapture(); if let Some(a) = app() { at(a); a.ui.io.held = false } redraw(h) }
        0x102 => { if let Some(a) = app() { if let Some(c) = char::from_u32(w as u32) { a.ui.io.text.push(c) } } redraw(h) }
        0x100 | 0x104 if app().is_some_and(|a| matches!(a.modal, Modal::Key(_))) => { if let Some(a) = app() { a.ui.io.key = Some(w as i32) } redraw(h); let mut x = [0u64; 6]; eat(&mut x, h) }
        REFRESH => redraw(h), 0x113 => if app().is_some_and(|a| a.page == 0 && a.ready) { redraw(h) },
        DO => act(h), ENDED => if ended(h, w) { PostQuitMessage(0) },
        0x10 => { if busy() { return 0 } PostQuitMessage(0) }
        _ => return DefWindowProcW(h, m, w, l) } 0
}
/// Drops the characters of a key that was just captured.
unsafe fn eat(x: &mut [u64; 6], h: W) { #[link(name = "user32")] extern "system" { fn PeekMessageW(m: *mut [u64; 6], h: W, a: u32, b: u32, r: u32) -> i32; } while PeekMessageW(x, h, 0x102, 0x102, 1) != 0 {} }

pub unsafe fn run() {
    let cls = wide(CLASS); let old = FindWindowW(cls.as_ptr(), std::ptr::null()); if old != 0 && std::env::var_os("GC_SAVE").is_none() { ShowWindow(old, 5); SetForegroundWindow(old); return }
    let d = GetDC(0); let dpi = GetDeviceCaps(d, 88) as f32 / 96.0; ReleaseDC(0, d); let (sw, sh) = (GetSystemMetrics(0) as f32, GetSystemMetrics(1) as f32); let k = dpi.min(sw * 0.96 / SIZE.0).min(sh * 0.88 / SIZE.1);
    let inst = GetModuleHandleW(std::ptr::null()); RegisterClassW(&WndClass { style: 3, proc_: wndproc, a: 0, b: 0, inst, icon: LoadIconW(inst, 1), cursor: LoadCursorW(0, 32512), brush: 0, menu: std::ptr::null(), name: cls.as_ptr() });
    let mut r = [0, 0, (SIZE.0 * k) as i32, (SIZE.1 * k) as i32]; let st = 0x00CA0000; AdjustWindowRect(&mut r, st, 0); let (w, h) = (r[2] - r[0], r[3] - r[1]);
    let mut a = begin(k); let hwnd = CreateWindowExW(0, cls.as_ptr(), wide("WWP Recomp").as_ptr(), st, ((sw as i32 - w) / 2).max(0), ((sh as i32 - h) / 2).max(0), w, h, 0, 0, inst, 0); a.window = hwnd; *std::ptr::addr_of_mut!(APP) = Some(a);
    ShowWindow(hwnd, 5); SetForegroundWindow(hwnd); SetTimer(hwnd, 1, 1000, 0); let mut m = [0u64; 6]; while GetMessageW(&mut m, 0, 0, 0) > 0 { TranslateMessage(&m); DispatchMessageW(&m); }
}
