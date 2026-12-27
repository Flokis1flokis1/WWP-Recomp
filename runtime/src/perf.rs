//! Frame timing (GC_PERF=file.csv): what each frame cost, without the wait that paces the game at 60 per second.
use std::{io::Write, sync::{atomic::{AtomicU64, Ordering::Relaxed}, LazyLock, Mutex}, time::Instant};
static OUT: LazyLock<Option<Mutex<(std::io::BufWriter<std::fs::File>, Option<Instant>)>>> = LazyLock::new(|| {
    let mut f = std::io::BufWriter::new(std::fs::File::create(std::env::var_os("GC_PERF")?).ok()?); let _ = writeln!(f, "frame,interval_us,work_us,submit_us,run_us,present_us,draws,shader_us,texture_us"); Some(Mutex::new((f, None)))
});
pub static SUBMIT: AtomicU64 = AtomicU64::new(0); pub static RUN: AtomicU64 = AtomicU64::new(0); pub static PRESENT: AtomicU64 = AtomicU64::new(0); pub static DRAWS: AtomicU64 = AtomicU64::new(0);
pub static SHADER: AtomicU64 = AtomicU64::new(0); pub static TEXTURE: AtomicU64 = AtomicU64::new(0);
pub fn on() -> bool { OUT.is_some() }
/// Runs `f` and adds its duration to `to`.
pub fn time<R>(to: &AtomicU64, f: impl FnOnce() -> R) -> R { if !on() { return f() } let t = Instant::now(); let r = f(); to.fetch_add(t.elapsed().as_micros() as u64, Relaxed); r }
/// End of a frame: `wait` is called to pace the game and is left out of `work_us`.
pub fn frame(n: u64, wait: impl FnOnce()) {
    let Some(o) = &*OUT else { return wait() }; let end = Instant::now(); wait(); let start = Instant::now();
    let mut g = o.lock().unwrap(); let v: Vec<u64> = [&SUBMIT, &RUN, &PRESENT, &DRAWS, &SHADER, &TEXTURE].iter().map(|a| a.swap(0, Relaxed)).collect();
    if let Some(p) = g.1 { let _ = writeln!(g.0, "{n},{},{},{},{},{},{},{},{}", (start - p).as_micros(), (end - p).as_micros(), v[0], v[1], v[2], v[3], v[4], v[5]); }
    g.1 = Some(start); if n % 60 == 0 { let _ = g.0.flush(); }
}
