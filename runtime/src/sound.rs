//! The thread that paces the game's audio renderer and feeds the output (`sound_win.rs`, `sound_linux.rs`).
use crate::{audio, kernel, log};
use std::{fs::File, io::{Seek, SeekFrom, Write}, time::{Duration, Instant}};
#[cfg_attr(windows, path = "sound_win.rs")] #[cfg_attr(not(windows), path = "sound_linux.rs")] mod output;
use output::Out;

/// 5 ms, the console's audio frame.
pub const FRAME: usize = 240;
/// Audio kept queued in the system before each frame is added. The engine of Windows takes 10 ms at a time; on Linux more is kept if there are gaps.
const TARGET: u32 = 960;
/// GC_WAV=file.wav keeps a copy of everything that is played.
struct Wav(File, u32);
impl Wav {
    fn new() -> Option<Wav> { let mut w = Wav(File::create(std::env::var("GC_WAV").ok()?).ok()?, 0); w.header().ok()?; Some(w) }
    fn header(&mut self) -> std::io::Result<()> { let mut h = Vec::from(*b"RIFF"); h.extend((36 + self.1).to_le_bytes()); h.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0"); h.extend(48000u32.to_le_bytes()); h.extend(192000u32.to_le_bytes()); h.extend(b"\x04\0\x10\0data"); h.extend(self.1.to_le_bytes()); self.0.seek(SeekFrom::Start(0))?; self.0.write_all(&h)?; self.0.seek(SeekFrom::End(0)).map(|_| ()) }
    fn add(&mut self, s: &[[f32; 2]]) -> std::io::Result<()> { let b: Vec<u8> = s.iter().flatten().flat_map(|v| ((v * 32767.0) as i16).to_le_bytes()).collect(); self.0.write_all(&b)?; self.1 += b.len() as u32; if self.1 % 192000 == 0 { self.header()? } Ok(()) }
}

/// Seconds until the next frame: 5 ms, stretched or shrunk by up to 1% so the queue stays at `target` whatever the sound card's real clock.
fn pace(avg: f64, target: u32) -> f64 { 0.005 * (1.0 + ((avg - target as f64) / 48000.0 / 2.0).clamp(-0.01, 0.01)) }

/// Keeps the output's queue even.
struct Feed { target: u32, avg: f64, gaps: u32 }
impl Feed {
    fn new() -> Feed { Feed { target: TARGET, avg: TARGET as f64, gaps: 0 } }
    unsafe fn step(&mut self, o: &mut Out, buf: &[[f32; 2]]) -> Result<(), String> {
        let q = o.queued()?;
        if q == 0 { self.gaps += 1; self.target = (self.target + FRAME as u32).min(output::MOST); o.write(&vec![[0.0; 2]; self.target as usize])?; self.avg = self.target as f64 }
        else if q > self.target.saturating_add(output::EXCESS) { self.avg = self.target as f64; return Ok(()) } // the sound would be late: this frame is left out
        else { self.avg += (q as f64 - self.avg) * 0.02 }
        o.write(buf)
    }
}

/// GC_VOLUME=0..100 and GC_MUTE=1 (silent while another window is in front).
fn level(b: &mut [[f32; 2]]) {
    static SET: std::sync::OnceLock<(f32, bool)> = std::sync::OnceLock::new(); let (v, quiet) = *SET.get_or_init(|| (gain(&std::env::var("GC_VOLUME").unwrap_or_default()), std::env::var("GC_MUTE").is_ok_and(|v| v == "1")));
    let v = if quiet && !crate::gl::in_front() { 0.0 } else { v }; if v != 1.0 { for s in b.iter_mut().flatten() { *s *= v } }
}
/// Squared, so that half way sounds like half.
fn gain(s: &str) -> f32 { let v = s.parse::<f32>().unwrap_or(100.0).clamp(0.0, 100.0) / 100.0; v * v }

pub fn start(event: Option<usize>) { std::thread::Builder::new().name("audio".into()).spawn(move || unsafe { run(event) }).unwrap(); }
unsafe fn run(event: Option<usize>) {
    crate::sys::join(); output::priority(); let mut feed = Feed::new();
    let (mut out, mut wav, mut retry, mut told): (Option<Out>, _, _, _) = (None, Wav::new(), Instant::now(), String::new());
    let (mut t, mut report) = (Instant::now(), Instant::now()); let mut buf = [[0f32; 2]; FRAME];
    loop {
        if out.is_none() && Instant::now() >= retry {
            match Out::open(feed.target) { Ok(o) => { log!("audio: output open, queue of {} frames", o.size); out = Some(o); feed.avg = feed.target as f64; t = Instant::now(); told.clear() }
                Err(e) => { if e != told { log!("audio: no sound output: {e}"); told = e } retry = Instant::now() + Duration::from_secs(2) } }
        }
        audio::render(&mut buf); level(&mut buf); if let Some(e) = event { kernel::signal(e) }
        if let Some(w) = &mut wav { if w.add(&buf).is_err() { wav = None } }
        if let Some(o) = &mut out {
            if let Err(e) = feed.step(o, &buf) { log!("audio: output lost: {e}"); out = None; retry = Instant::now() }
        }
        if feed.gaps > 0 && report.elapsed().as_secs() >= 5 { log!("audio: {} sound gaps in the last seconds; queue at {}", feed.gaps, feed.target); feed.gaps = 0; report = Instant::now() }
        t += Duration::from_secs_f64(if out.is_some() { pace(feed.avg, feed.target) } else { 0.005 }); let now = Instant::now(); if now > t + Duration::from_millis(100) { t = now }
        std::thread::sleep(t.saturating_duration_since(now));
    }
}

#[cfg(test)] mod tests {
    use super::*;
    #[test] fn volume() { assert_eq!((gain(""), gain("0"), gain("50"), gain("999")), (1.0, 0.0, 0.25, 1.0)) }
    #[test] fn pace_follows_the_queue() { assert_eq!(pace(TARGET as f64, TARGET), 0.005); assert!(pace(1500.0, TARGET) > 0.005 && pace(400.0, TARGET) < 0.005); assert!((pace(1e9, TARGET) - 0.00505).abs() < 1e-12) }
}
