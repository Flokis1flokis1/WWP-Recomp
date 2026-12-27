//! Sound output on Linux: ALSA's default device, which PipeWire and PulseAudio also provide.
use crate::sys::library;
use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void, CStr};
type P = *mut c_void;
library! { Alsa: "libasound.so.2";
    fn snd_pcm_open(*mut P, *const c_char, c_int, c_int) -> c_int; fn snd_pcm_close(P) -> c_int; fn snd_strerror(c_int) -> *const c_char;
    fn snd_pcm_hw_params_malloc(*mut P) -> c_int; fn snd_pcm_hw_params_free(P); fn snd_pcm_hw_params_any(P, P) -> c_int; fn snd_pcm_hw_params_set_access(P, P, c_int) -> c_int; fn snd_pcm_hw_params_set_format(P, P, c_int) -> c_int; fn snd_pcm_hw_params_set_channels(P, P, c_uint) -> c_int; fn snd_pcm_hw_params_set_rate_resample(P, P, c_uint) -> c_int; fn snd_pcm_hw_params_set_rate(P, P, c_uint, c_int) -> c_int;
    fn snd_pcm_hw_params_set_period_size_near(P, P, *mut c_ulong, *mut c_int) -> c_int; fn snd_pcm_hw_params_set_buffer_size_near(P, P, *mut c_ulong) -> c_int; fn snd_pcm_hw_params(P, P) -> c_int; fn snd_pcm_hw_params_get_buffer_size(P, *mut c_ulong) -> c_int;
    fn snd_pcm_avail(P) -> c_long; fn snd_pcm_writei(P, *const [f32; 2], c_ulong) -> c_long; fn snd_pcm_recover(P, c_int, c_int) -> c_int; fn snd_pcm_state(P) -> c_int; fn snd_pcm_start(P) -> c_int; }
fn ok(a: &Alsa, what: &str, r: c_int) -> Result<c_int, String> { if r < 0 { Err(format!("{what}: {}", unsafe { CStr::from_ptr((a.snd_strerror)(r)) }.to_string_lossy())) } else { Ok(r) } }
/// Longest queue after sound gaps: 60 ms.
pub const MOST: u32 = 2880;
/// A server that starts slowly lets the queue grow; what is this much above the target is taken back.
pub const EXCESS: u32 = 960;
pub struct Out { a: &'static Alsa, h: P, pub size: u32 }
impl Drop for Out { fn drop(&mut self) { unsafe { (self.a.snd_pcm_close)(self.h); } } }
impl Out {
    /// Starts with `fill` silent frames queued.
    pub unsafe fn open(fill: u32) -> Result<Out, String> {
        let a = Alsa::get()?; let mut h = std::ptr::null_mut(); let mut open = |n: &std::ffi::CStr| (a.snd_pcm_open)(&mut h, n.as_ptr(), 0, 1 /* never wait */);
        // Some systems have the sound server's plugin without making it the default.
        let r = open(c"default"); if r < 0 && open(c"pipewire") < 0 && open(c"pulse") < 0 { ok(a, "the default device", r)?; } let mut o = Out { a, h, size: 0 };
        let mut p = std::ptr::null_mut(); ok(a, "hw_params_malloc", (a.snd_pcm_hw_params_malloc)(&mut p))?; let r = o.setup(p); (a.snd_pcm_hw_params_free)(p); r?;
        o.write(&vec![[0.0; 2]; fill as usize])?; Ok(o)
    }
    unsafe fn setup(&mut self, p: P) -> Result<(), String> {
        let (a, h) = (self.a, self.h); let e = |w: &str, r| ok(a, w, r); e("hw_params_any", (a.snd_pcm_hw_params_any)(h, p))?; e("resample", (a.snd_pcm_hw_params_set_rate_resample)(h, p, 1))?; e("access", (a.snd_pcm_hw_params_set_access)(h, p, 3))?; e("format", (a.snd_pcm_hw_params_set_format)(h, p, 14 /* float */))?; e("channels", (a.snd_pcm_hw_params_set_channels)(h, p, 2))?; e("rate", (a.snd_pcm_hw_params_set_rate)(h, p, 48000, 0))?;
        // Sound servers take the period as the latency that is wanted.
        let mut n: c_ulong = super::FRAME as c_ulong; let mut d = 0; e("period", (a.snd_pcm_hw_params_set_period_size_near)(h, p, &mut n, &mut d))?; let mut b: c_ulong = 4800; e("buffer", (a.snd_pcm_hw_params_set_buffer_size_near)(h, p, &mut b))?; e("hw_params", (a.snd_pcm_hw_params)(h, p))?; e("buffer size", (a.snd_pcm_hw_params_get_buffer_size)(p, &mut b))?; self.size = b as u32; Ok(())
    }
    /// Frames not played yet; 0 after a gap.
    pub unsafe fn queued(&mut self) -> Result<u32, String> { let n = (self.a.snd_pcm_avail)(self.h); if n < 0 { ok(self.a, "output", (self.a.snd_pcm_recover)(self.h, n as c_int, 1))?; return Ok(0) } Ok(self.size.saturating_sub(n as u32)) }
    /// What does not fit is left out.
    pub unsafe fn write(&mut self, s: &[[f32; 2]]) -> Result<(), String> {
        let mut r = (self.a.snd_pcm_writei)(self.h, s.as_ptr(), s.len() as c_ulong); if r == -11 { return Ok(()) } if r < 0 { ok(self.a, "output", (self.a.snd_pcm_recover)(self.h, r as c_int, 1))?; r = (self.a.snd_pcm_writei)(self.h, s.as_ptr(), s.len() as c_ulong); if r != -11 { ok(self.a, "output", r as c_int)?; } }
        if (self.a.snd_pcm_state)(self.h) == 2 /* prepared */ { (self.a.snd_pcm_start)(self.h); } Ok(())
    }
}
/// The calling thread must not wait for others, where the system lets normal programs ask for that.
pub unsafe fn priority() { extern "C" { fn sched_setscheduler(p: c_int, how: c_int, v: *const c_int) -> c_int; } sched_setscheduler(0, 2 | 0x4000_0000, &5); }
#[cfg(test)] mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    /// Needs a sound server. The same rhythm as `sound::run`: a frame every 5 ms.
    #[test] #[ignore] fn the_queue_stays_even() { unsafe {
        let mut f = super::super::Feed::new(); let mut o = Out::open(f.target).unwrap(); assert!(o.size >= 1920); let (mut t, mut late, mut high) = (Instant::now(), 0, 0);
        for part in 0..10 { let (mut low, before) = (u32::MAX, f.gaps); high = 0; for _ in 0..100 { let q = o.queued().unwrap(); (low, high) = (low.min(q), high.max(q)); f.step(&mut o, &[[0.1; 2]; 240]).unwrap(); t += Duration::from_secs_f64(super::super::pace(f.avg, f.target)); std::thread::sleep(t.saturating_duration_since(Instant::now())) } if part >= 6 { late += f.gaps - before } eprintln!("{part}: queue from {low} to {high} of {}, target {}, {} gaps", o.size, f.target, f.gaps) }
        assert!(high <= f.target + EXCESS + 240, "{high}");
        assert!(late <= 2, "{late}"); assert!(o.queued().unwrap() < o.size); std::thread::sleep(Duration::from_millis(400)); assert_eq!(o.queued().unwrap(), 0); o.write(&[[0.0; 2]; 960]).unwrap(); assert!(o.queued().unwrap() > 0); // goes on after a gap
    } }
}
