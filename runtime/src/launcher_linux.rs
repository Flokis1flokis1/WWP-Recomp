//! The launcher's window on Linux (X11 or XWayland).
use super::*;
use crate::x11::{self, Display, Event, Id, VisualInfo};
use std::{collections::VecDeque, ffi::{c_int, c_void}, io::{ErrorKind, PipeReader, PipeWriter, Read, Write}, os::fd::AsRawFd, sync::{atomic::{AtomicBool, Ordering::SeqCst}, OnceLock}};
pub use x11::key_name;
/// The user chose a folder, or there is no program to ask for one.
const PICKED: u32 = 0x8003;
static QUEUE: Mutex<VecDeque<(u32, usize)>> = Mutex::new(VecDeque::new()); static CHOICE: Mutex<Option<PathBuf>> = Mutex::new(None); static ASKING: AtomicBool = AtomicBool::new(false);
fn bell() -> &'static (PipeReader, PipeWriter) { static P: OnceLock<(PipeReader, PipeWriter)> = OnceLock::new(); P.get_or_init(|| std::io::pipe().expect("pipe")) }
/// From any thread: `run` receives it.
pub fn post(_: usize, m: u32, w: usize) { QUEUE.lock().unwrap().push_back((m, w)); let _ = (&bell().1).write(&[1]); }
pub fn game_open() -> bool { sys::locked("game") }

/// Only the thread of the window uses this.
struct Shell { d: Display, id: Id, visual: VisualInfo, gc: *mut c_void, image: *mut c_void }
static mut SHELL: Option<Shell> = None;
unsafe fn shell() -> Option<&'static mut Shell> { (*std::ptr::addr_of_mut!(SHELL)).as_mut() }
pub fn hide(_: usize) { unsafe { if let Some(s) = shell() { (s.d.x.XWithdrawWindow)(s.d.d, s.id, s.d.screen); (s.d.x.XFlush)(s.d.d); } } }
pub fn show(_: usize) { unsafe { if let Some(s) = shell() { raise(&s.d, s.id) } } }
unsafe fn raise(d: &Display, w: Id) { (d.x.XMapRaised)(d.d, w); d.manager(w, "_NET_ACTIVE_WINDOW", [1, 0, 0, 0, 0]) }
pub unsafe fn paint(_: usize, ui: &Ui) {
    let Some(s) = shell() else { return }; let (w, h) = ui.canvas.size(); let p = ui.canvas.px(); if s.image.is_null() { s.image = (s.d.x.XCreateImage)(s.d.d, s.visual.visual, s.visual.depth as u32, 2, 0, p, w as u32, h as u32, 32, 0) }
    if !s.image.is_null() { (s.d.x.XPutImage)(s.d.d, s.id, s.gc, s.image, 0, 0, 0, 0, w as u32, h as u32); (s.d.x.XFlush)(s.d.d); }
}
/// Starts a program that lives on its own.
fn start(c: &mut Command) -> std::io::Result<()> { let mut p = c.stdin(Stdio::null()).spawn()?; std::thread::spawn(move || p.wait()); Ok(()) }
pub fn open(p: &Path) -> std::io::Result<()> { start(Command::new("xdg-open").arg(p)).map_err(|e| if e.kind() == ErrorKind::NotFound { std::io::Error::other(format!("xdg-open is not installed. The file is here:\n{}", p.display())) } else { e }) }
pub fn test_pads(a: &mut App) -> std::io::Result<()> { crate::input::start_pads(); a.modal = Modal::Pads; Ok(()) }
/// Asks for the game folder with the dialog of the desktop; the answer arrives as `PICKED`.
pub unsafe fn pick(h: usize) {
    if ASKING.swap(true, SeqCst) { return } let title = "Choose the folder with exefs and romfs"; let kde = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.contains("KDE"));
    std::thread::spawn(move || {
        let home = std::env::var("HOME").unwrap_or("/".into()); let k: Vec<&str> = vec!["kdialog", "--title", title, "--getexistingdirectory", &home]; let z = |n| vec![n, "--file-selection", "--directory", "--title", title]; let mut v = vec![z("zenity"), z("qarma"), z("yad")]; if kde { v.insert(0, k) } else { v.push(k) }
        let mut none = true; for c in v { match Command::new(c[0]).args(&c[1..]).stderr(Stdio::null()).output() { Err(e) if e.kind() == ErrorKind::NotFound => continue, Ok(o) if o.status.success() => { let s = String::from_utf8_lossy(&o.stdout); let s = s.trim_end_matches('\n'); if !s.is_empty() { *CHOICE.lock().unwrap() = Some(s.into()) } } _ => {} } none = false; break }
        ASKING.store(false, SeqCst); post(h, PICKED, none as usize) });
}
unsafe fn event(s: &Shell, ic: Option<*mut c_void>, e: &mut Event) -> bool {
    let Some(a) = app() else { return true }; let at = |e: &Event| (x11::field(e, 64) as f32 / a.ui.k, x11::field(e, 68) as f32 / a.ui.k); let mine = x11::field(e, 84) == 1; // left button
    match x11::kind(e) {
        x11::EXPOSE => {} x11::MOTION => a.ui.io.mouse = at(e),
        x11::PRESS if mine => { a.ui.io.mouse = at(e); a.ui.io.click = true; a.ui.io.held = true; redraw(0); return false } x11::RELEASE if mine => { a.ui.io.mouse = at(e); a.ui.io.held = false; redraw(0); return false }
        x11::KEY_PRESS if matches!(a.modal, Modal::Key(_)) => { let k = s.d.key(e); if k == 0 { return false } a.ui.io.key = Some(k); redraw(0); return false }
        x11::KEY_PRESS => { let mut b = [0u8; 64]; let (mut sym, mut st) = (0, 0); let n = match ic { Some(ic) => (s.d.x.Xutf8LookupString)(ic, e, b.as_mut_ptr(), 64, &mut sym, &mut st), None => (s.d.x.XLookupString)(e, b.as_mut_ptr(), 64, &mut sym, std::ptr::null_mut()) }; let b = &b[..n.clamp(0, 64) as usize];
            a.ui.io.text += &match std::str::from_utf8(b) { Ok(t) => t.to_string(), Err(_) => b.iter().map(|c| *c as char).collect() }; redraw(0); return false }
        _ => return false } true
}
#[repr(C)] struct Poll { fd: c_int, want: i16, got: i16 } extern "C" { fn poll(p: *mut Poll, n: usize, ms: c_int) -> c_int; }
pub unsafe fn run() {
    let d = match Display::open() { Ok(d) => d, Err(e) => { eprintln!("error: {e}\nWithout a window: wwp-recomp --recompile <game folder>"); sys::quit(1) } };
    // Only one launcher: another one brings the first to the front. Its lock file holds the number of its window.
    let mut lock = std::fs::File::options().create(true).read(true).write(true).truncate(false).open(sys::lock_file("launcher")).ok().filter(|_| std::env::var_os("GC_SAVE").is_none());
    if let Some(f) = &mut lock { if matches!(f.try_lock(), Err(std::fs::TryLockError::WouldBlock)) { let mut t = String::new(); let _ = f.read_to_string(&mut t); if let Ok(w) = t.trim().parse() { if !game_open() { raise(&d, w); (d.x.XSync)(d.d, 0); } } return } }
    let dpi = (d.x.XGetDefault)(d.d, c"Xft".as_ptr(), c"dpi".as_ptr()); let dpi = if dpi.is_null() { 96.0 } else { std::ffi::CStr::from_ptr(dpi).to_string_lossy().trim().parse::<f32>().unwrap_or(96.0) }; let (sw, sh) = ((d.x.XDisplayWidth)(d.d, d.screen) as f32, (d.x.XDisplayHeight)(d.d, d.screen) as f32); let k = (dpi / 96.0).clamp(0.5, 4.0).min(sw * 0.96 / SIZE.0).min(sh * 0.88 / SIZE.1);
    let mut v = VisualInfo::default(); if (d.x.XMatchVisualInfo)(d.d, d.screen, 24, 4, &mut v) == 0 { eprintln!("error: this screen has no 24-bit colour"); sys::quit(1) }
    let a = begin(k); let (w, h) = a.ui.canvas.size(); if a.todo.is_some() { post(0, DO, 0) } *std::ptr::addr_of_mut!(APP) = Some(a);
    let id = d.window(&v, w, h, "WWP Recomp", "wwp-recomp", 0x2_804D /* keys, left button, motion, exposure, structure */); let s = w as i64 | (h as i64) << 32; (d.x.XSetWMNormalHints)(d.d, id, &[0x30, 0, 0, s, s, 0, 0, 0, 0, 0]);
    let gc = (d.x.XCreateGC)(d.d, id, 0, 0); let ic = x11::input_context(&d, id); *std::ptr::addr_of_mut!(SHELL) = Some(Shell { d, id, visual: v, gc, image: std::ptr::null_mut() }); show(0);
    if let Some(f) = &mut lock { use std::io::Seek; let _ = f.set_len(0).and_then(|_| f.rewind()).and_then(|_| write!(f, "{id}")); }
    loop {
        let s = shell().unwrap(); let mut dirty = false;
        while s.d.pending() { let mut e = s.d.next(); let picking = app().is_some_and(|a| matches!(a.modal, Modal::Key(_))); if !picking && (s.d.x.XFilterEvent)(&e, 0) != 0 { continue } if s.d.closes(&e) { if busy() { continue } return } dirty |= event(s, ic, &mut e) }
        while let Some((m, w)) = { let m = QUEUE.lock().unwrap().pop_front(); m } { match m { DO => act(0), ENDED => if ended(0, w) { return }, PICKED => { let p = CHOICE.lock().unwrap().take(); if let Some(a) = app() { if let Some(p) = p { a.game_folder(&p) } else if w == 1 { a.say("Game folder", "No program to choose a folder was found: install zenity or kdialog, or put the game in a folder named \"game\" beside WWP Recomp and open it again.") } } dirty = true } _ => dirty = true } }
        if dirty { redraw(0) } if s.d.pending() || !QUEUE.lock().unwrap().is_empty() { continue }
        let live = app().is_some_and(|a| matches!(a.modal, Modal::Pads)); let mut p = [Poll { fd: (s.d.x.XConnectionNumber)(s.d.d), want: 1, got: 0 }, Poll { fd: bell().0.as_raw_fd(), want: 1, got: 0 }];
        if poll(p.as_mut_ptr(), 2, if live { 40 } else { 1000 }) == 0 && (live || app().is_some_and(|a| a.page == 0 && a.ready)) { redraw(0) } if p[1].got & 1 != 0 { let _ = (&bell().0).read(&mut [0u8; 256]); }
    }
}
