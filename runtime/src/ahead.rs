//! Faster start from a cold disk: the files used before the first image are listed in `cache/start.txt`, and in the next session
//! a few threads read them in advance, so that the system already has them in memory when the game asks for them.
use std::{collections::HashSet, fs, io::Read, os::windows::fs::OpenOptionsExt, path::Path, sync::{atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst}, Mutex}};
const THREADS: usize = 4; // more of them compete with the game for the disk
static DONE: AtomicBool = AtomicBool::new(false); static NEXT: AtomicUsize = AtomicUsize::new(0);
static SEEN: Mutex<Option<(HashSet<String>, Vec<String>)>> = Mutex::new(None);

fn list() -> Option<std::path::PathBuf> { crate::pcm::dir().map(|d| d.join("start.txt")) }
/// GC_AHEAD=0 turns this off.
pub fn start() {
    if std::env::var("GC_AHEAD").as_deref() == Ok("0") { DONE.store(true, SeqCst); return }
    let Some(t) = list().and_then(|f| fs::read_to_string(f).ok()) else { return }; let files: &'static [String] = t.lines().map(str::to_string).collect::<Vec<_>>().leak();
    for _ in 0..THREADS { std::thread::spawn(move || { let mut b = vec![0u8; 1 << 20];
        while let Some(p) = files.get(NEXT.fetch_add(1, SeqCst)) {
            let Ok(mut f) = fs::File::options().read(true).custom_flags(0x0800_0000 /* sequential */).open(p) else { continue };
            loop { if DONE.load(SeqCst) { return } if !matches!(f.read(&mut b), Ok(n) if n > 0) { break } } } }); }
}
/// The game used this file.
pub fn used(p: &Path) {
    if DONE.load(SeqCst) { return } let Some(p) = p.to_str() else { return };
    let mut g = SEEN.lock().unwrap(); let (set, order) = g.get_or_insert_default(); if set.insert(p.to_string()) { order.push(p.to_string()) }
}
/// The first image is ready: stops reading and keeps the list for the next session.
pub fn ready() {
    if DONE.swap(true, SeqCst) { return }
    std::thread::spawn(|| { let (Some(f), Some((_, v))) = (list(), SEEN.lock().unwrap().take()) else { return }; let s = v.join("\n"); if fs::read_to_string(&f).is_ok_and(|o| o == s) { return }
        let t = f.with_extension("tmp"); if fs::write(&t, s).and_then(|_| fs::rename(&t, &f)).is_err() { let _ = fs::remove_file(&t); } });
}
