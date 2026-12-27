//! Windows audio output (WASAPI, shared mode) and the thread that paces the game's audio renderer.
use crate::{audio, kernel, log};
use std::{ffi::c_void, fs::File, io::{Seek, SeekFrom, Write}, time::{Duration, Instant}};
type P = *mut c_void;
#[repr(C)] struct Guid(u32, u16, u16, [u8; 8]);
const ENUMERATOR: Guid = Guid(0xBCDE0395, 0xE52F, 0x467C, [0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E]);
const I_ENUMERATOR: Guid = Guid(0xA95664D2, 0x9614, 0x4F35, [0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6]);
const I_CLIENT: Guid = Guid(0x1CB9AD4C, 0xDBFA, 0x4C32, [0xB1, 0x78, 0xC2, 0xF5, 0x68, 0xA7, 0x03, 0xB2]);
const I_RENDER: Guid = Guid(0xF294ACFC, 0x3146, 0x4483, [0xA7, 0xBF, 0xAD, 0xDC, 0xA7, 0xC2, 0x60, 0xE2]);
#[repr(C, packed)] struct WaveFormat { tag: u16, channels: u16, rate: u32, bytes: u32, align: u16, bits: u16, extra: u16 }
#[link(name = "ole32")] extern "system" { fn CoInitializeEx(r: P, f: u32) -> i32; fn CoCreateInstance(c: *const Guid, o: P, ctx: u32, i: *const Guid, out: *mut P) -> i32; }
#[link(name = "kernel32")] extern "system" { fn LoadLibraryA(n: *const u8) -> usize; fn GetProcAddress(h: usize, n: *const u8) -> usize; }

/// Calls entry `$n` of a COM object's method table.
macro_rules! com { ($o:expr, $n:expr $(, $a:expr => $t:ty)*) => {{ let o: P = $o; let f: unsafe extern "system" fn(P $(, $t)*) -> i32 = std::mem::transmute(*(*(o as *const *const usize)).add($n)); f(o $(, $a)*) }} }
struct Com(P);
impl Drop for Com { fn drop(&mut self) { unsafe { com!(self.0, 2); } } }
fn ok(what: &str, r: i32) -> Result<(), String> { if r < 0 { Err(format!("{what} failed ({r:#010x})")) } else { Ok(()) } }

/// 5 ms, the console's audio frame.
pub const FRAME: usize = 240;
/// Audio kept queued in Windows before each frame is added. Its engine takes 10 ms at a time.
const TARGET: u32 = 960;
struct Out { render: Com, client: Com, size: u32 }
impl Out {
    unsafe fn open() -> Result<Out, String> {
        let mut p: P = std::ptr::null_mut(); let nil = std::ptr::null_mut();
        ok("CoCreateInstance", CoCreateInstance(&ENUMERATOR, nil, 1, &I_ENUMERATOR, &mut p))?; let en = Com(p);
        ok("GetDefaultAudioEndpoint", com!(en.0, 4, 0 => u32, 0 => u32, &mut p => *mut P))?; let dev = Com(p);
        ok("Activate", com!(dev.0, 3, &I_CLIENT => *const Guid, 1 => u32, nil => P, &mut p => *mut P))?; let client = Com(p);
        let f = WaveFormat { tag: 3, channels: 2, rate: 48000, bytes: 48000 * 8, align: 8, bits: 32, extra: 0 };
        // Windows converts to whatever rate and channel count the device is set to.
        ok("Initialize", com!(client.0, 3, 0 => u32, 0x8800_0000 => u32, 1_000_000 => i64, 0 => i64, &f => *const WaveFormat, nil => P))?;
        let mut size = 0; ok("GetBufferSize", com!(client.0, 4, &mut size => *mut u32))?;
        ok("GetService", com!(client.0, 14, &I_RENDER => *const Guid, &mut p => *mut P))?;
        let mut o = Out { render: Com(p), client, size }; o.write(&[[0.0; 2]; TARGET as usize])?; ok("Start", com!(o.client.0, 10))?; Ok(o)
    }
    unsafe fn queued(&mut self) -> Result<u32, String> { let mut n = 0; ok("GetCurrentPadding", com!(self.client.0, 6, &mut n => *mut u32))?; Ok(n) }
    unsafe fn write(&mut self, s: &[[f32; 2]]) -> Result<(), String> {
        let n = s.len().min((self.size - self.queued()?.min(self.size)) as usize); if n == 0 { return Ok(()) }
        let mut p: *mut [f32; 2] = std::ptr::null_mut(); ok("GetBuffer", com!(self.render.0, 3, n as u32 => u32, &mut p => *mut *mut [f32; 2]))?;
        std::ptr::copy_nonoverlapping(s.as_ptr(), p, n); ok("ReleaseBuffer", com!(self.render.0, 4, n as u32 => u32, 0 => u32))
    }
}

/// GC_WAV=file.wav keeps a copy of everything that is played.
struct Wav(File, u32);
impl Wav {
    fn new() -> Option<Wav> { let mut w = Wav(File::create(std::env::var("GC_WAV").ok()?).ok()?, 0); w.header().ok()?; Some(w) }
    fn header(&mut self) -> std::io::Result<()> { let mut h = Vec::from(*b"RIFF"); h.extend((36 + self.1).to_le_bytes()); h.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0"); h.extend(48000u32.to_le_bytes()); h.extend(192000u32.to_le_bytes()); h.extend(b"\x04\0\x10\0data"); h.extend(self.1.to_le_bytes()); self.0.seek(SeekFrom::Start(0))?; self.0.write_all(&h)?; self.0.seek(SeekFrom::End(0)).map(|_| ()) }
    fn add(&mut self, s: &[[f32; 2]]) -> std::io::Result<()> { let b: Vec<u8> = s.iter().flatten().flat_map(|v| ((v * 32767.0) as i16).to_le_bytes()).collect(); self.0.write_all(&b)?; self.1 += b.len() as u32; if self.1 % 192000 == 0 { self.header()? } Ok(()) }
}

/// Seconds until the next frame: 5 ms, stretched or shrunk by up to 1% so the queue stays at `TARGET` whatever the sound card's real clock.
fn pace(avg: f64) -> f64 { 0.005 * (1.0 + ((avg - TARGET as f64) / 48000.0 / 2.0).clamp(-0.01, 0.01)) }

/// GC_VOLUME=0..100 and GC_MUTE=1 (silent while another window is in front).
fn level(b: &mut [[f32; 2]]) {
    static SET: std::sync::OnceLock<(f32, bool)> = std::sync::OnceLock::new(); let (v, quiet) = *SET.get_or_init(|| (gain(&std::env::var("GC_VOLUME").unwrap_or_default()), std::env::var("GC_MUTE").is_ok_and(|v| v == "1")));
    let v = if quiet && !crate::gl::in_front() { 0.0 } else { v }; if v != 1.0 { for s in b.iter_mut().flatten() { *s *= v } }
}
/// Squared, so that half way sounds like half.
fn gain(s: &str) -> f32 { let v = s.parse::<f32>().unwrap_or(100.0).clamp(0.0, 100.0) / 100.0; v * v }

pub fn start(event: Option<usize>) { std::thread::Builder::new().name("audio".into()).spawn(move || unsafe { run(event) }).unwrap(); }
unsafe fn run(event: Option<usize>) {
    crate::lazy::join(); CoInitializeEx(std::ptr::null_mut(), 0);
    let h = LoadLibraryA(b"avrt.dll\0".as_ptr()); let f = if h != 0 { GetProcAddress(h, b"AvSetMmThreadCharacteristicsA\0".as_ptr()) } else { 0 };
    if f != 0 { let f: unsafe extern "system" fn(*const u8, *mut u32) -> usize = std::mem::transmute(f); let mut i = 0; f(b"Pro Audio\0".as_ptr(), &mut i); }
    let (mut out, mut wav, mut retry, mut told): (Option<Out>, _, _, _) = (None, Wav::new(), Instant::now(), String::new());
    let (mut t, mut avg, mut gaps, mut report) = (Instant::now(), TARGET as f64, 0u32, Instant::now()); let mut buf = [[0f32; 2]; FRAME];
    loop {
        if out.is_none() && Instant::now() >= retry {
            match Out::open() { Ok(o) => { log!("audio: Windows output open, queue of {} frames", o.size); out = Some(o); avg = TARGET as f64; t = Instant::now(); told.clear() }
                Err(e) => { if e != told { log!("audio: no sound output: {e}"); told = e } retry = Instant::now() + Duration::from_secs(2) } }
        }
        audio::render(&mut buf); level(&mut buf); if let Some(e) = event { kernel::signal(e) }
        if let Some(w) = &mut wav { if w.add(&buf).is_err() { wav = None } }
        if let Some(o) = &mut out {
            let r = o.queued().and_then(|q| { if q == 0 { gaps += 1; o.write(&[[0.0; 2]; TARGET as usize])?; avg = TARGET as f64 } else { avg += (q as f64 - avg) * 0.02 } o.write(&buf) });
            if let Err(e) = r { log!("audio: output lost: {e}"); out = None; retry = Instant::now() }
        }
        if gaps > 0 && report.elapsed().as_secs() >= 5 { log!("audio: {gaps} sound gaps in the last seconds"); gaps = 0; report = Instant::now() }
        t += Duration::from_secs_f64(if out.is_some() { pace(avg) } else { 0.005 }); let now = Instant::now(); if now > t + Duration::from_millis(100) { t = now }
        std::thread::sleep(t.saturating_duration_since(now));
    }
}

#[cfg(test)] mod tests {
    use super::*;
    #[test] fn volume() { assert_eq!((gain(""), gain("0"), gain("50"), gain("999")), (1.0, 0.0, 0.25, 1.0)) }
    #[test] fn pace_follows_the_queue() { assert_eq!(pace(TARGET as f64), 0.005); assert!(pace(1500.0) > 0.005 && pace(400.0) < 0.005); assert!((pace(1e9) - 0.00505).abs() < 1e-12) }
}
