//! nn::audio voices: buffer bookkeeping and the mixer. `sound` asks for 5 ms at a time and plays it.
use a64::Ctx; use crate::log;
use std::{collections::{HashMap, HashSet, VecDeque}, sync::Mutex, time::Instant};
/// A queued guest `WaveBuffer`; the game gets the same pointer back once it has been played.
#[derive(Debug)] struct Wave { ptr: u64, data: u64, size: usize, start: i64, end: i64, looped: bool, last: bool }
impl Wave { fn len(&self) -> i64 { (self.end - self.start).max(0) }
    /// 16-bit sample `at` frames into the buffer. The console plays straight from the game's memory too.
    unsafe fn get(&self, at: i64, ch: usize, n: usize) -> f32 { let o = ((self.start + at) as usize * n + ch) * 2; if self.data == 0 || o + 2 > self.size { 0.0 } else { ((self.data as usize + o) as *const i16).read_unaligned() as f32 / 32768.0 } } }
type Gain = [[f32; 2]; 2]; // [source channel][left, right]
#[derive(Default, Debug)] struct Voice { rate: u32, channels: u32, state: u32, queue: VecDeque<Wave>, done: VecDeque<u64>, pos: i64, phase: u32, played: i64, gain: Gain, now: Option<Gain>, heard: [f32; 2], cut: bool, dry: Option<Instant> }
#[derive(Default)] struct St { voices: HashMap<u64, Voice>, pools: HashMap<u64, (u64, bool)>, tail: [f32; 2], last: Option<Instant>, late: f64, kinds: HashSet<(u32, u32, u32)> }
static S: Mutex<Option<St>> = Mutex::new(None);
fn st<R>(f: impl FnOnce(&mut St) -> R) -> R { f(S.lock().unwrap().get_or_insert_with(Default::default)) }
fn voice<R: Default>(p: u64, f: impl FnOnce(&mut Voice) -> R) -> R { st(|s| s.voices.get_mut(&p).map(f)).unwrap_or_default() }
const PLAY: u32 = 0; const STOP: u32 = 1; const MAX_WAVES: usize = 4; const RATE: u32 = 48000;

impl Voice {
    /// Moves `n` source frames ahead, handing back every buffer that ends on the way.
    fn advance(&mut self, mut n: i64) {
        while let Some(w) = self.queue.front() {
            let len = w.len(); let k = n.min((len - self.pos).max(0)); self.pos += k; self.played += k; n -= k;
            if self.pos < len { break }
            self.pos = 0; if w.looped && len > 0 { if n == 0 { break } continue } if w.last { self.played = 0 } self.cut = !w.last; let w = self.queue.pop_front().unwrap(); self.done.push_back(w.ptr) }
    }
    /// Current position, blended with the next frame when the rates differ.
    unsafe fn sample(&self, ch: usize) -> f32 {
        let Some(w) = self.queue.front() else { return 0.0 }; let n = self.channels as usize; let a = w.get(self.pos, ch, n); if self.phase == 0 { return a }
        let b = if self.pos + 1 < w.len() { w.get(self.pos + 1, ch, n) } else if w.looped { w.get(0, ch, n) } else { self.queue.get(1).map_or(a, |w| w.get(0, ch, n)) };
        a + (b - a) * self.phase as f32 / RATE as f32
    }
    /// Adds this voice to `out`. Volume changes glide over the block; what was sounding when it falls silent goes to `tail`.
    unsafe fn mix(&mut self, out: &mut [[f32; 2]], tail: &mut [f32; 2]) {
        self.advance(0); if self.state == PLAY && self.queue.is_empty() && std::mem::take(&mut self.cut) { self.dry = Some(Instant::now()) }
        if self.state != PLAY || self.queue.is_empty() { return self.silence(tail) }
        let (from, total) = (self.now.unwrap_or(self.gain), out.len() as f32); self.now = Some(self.gain);
        for (i, o) in out.iter_mut().enumerate() {
            if self.queue.is_empty() { return self.silence(tail) } let t = (i + 1) as f32 / total; self.heard = [0.0; 2];
            for c in 0..(self.channels as usize).min(2) { let s = self.sample(c); for d in 0..2 { self.heard[d] += s * (from[c][d] + (self.gain[c][d] - from[c][d]) * t) } }
            for d in 0..2 { o[d] += self.heard[d] }
            self.phase += self.rate; let n = self.phase / RATE; self.phase %= RATE; if n > 0 { self.advance(n as i64) }
        }
    }
    fn silence(&mut self, tail: &mut [f32; 2]) { for d in 0..2 { tail[d] += std::mem::take(&mut self.heard[d]) } }
    fn set(&mut self, s: u32) { self.state = s; if s == STOP { self.dry = None; self.cut = false; self.done.extend(self.queue.drain(..).map(|w| w.ptr)); self.pos = 0; self.played = 0; self.phase = 0 } }
}
/// The next block of the whole mix, within -1..1.
pub unsafe fn render(out: &mut [[f32; 2]]) { out.fill([0.0; 2]); st(|s| {
    let mut tail = s.tail; for v in s.voices.values_mut() { v.mix(out, &mut tail) }
    // A voice cut in mid-wave fades out instead of clicking.
    for o in out.iter_mut() { for d in 0..2 { o[d] = (o[d] + tail[d]).clamp(-1.0, 1.0); tail[d] *= 0.98 } } s.tail = tail.map(|t| if t.abs() < 1e-5 { 0.0 } else { t }) }) }
pub unsafe fn update(c: &mut Ctx) { st(|s| { let n = Instant::now(); let d = s.last.replace(n).map_or(0.0, |l| (n - l).as_secs_f64() * 1e3); s.late = d.max(s.late * 0.9); if d > 40.0 { log!("audio: the game went {d:.0} ms without updating the sound") } }); c.x[0] = 0 }
unsafe fn acquire(c: &mut Ctx) {
    let k = (c.x[2] as u32, c.x[3] as u32, c.x[4] as u32); let v = Voice { rate: k.0, channels: k.1, state: STOP, ..Default::default() };
    if st(|s| { if let Some(mut o) = s.voices.insert(c.x[1], v) { o.silence(&mut s.tail) } s.kinds.insert(k) }) { log!("audio: voice at {} Hz, {} channels{}", k.0, k.1, if k.2 == 2 { String::new() } else { format!(", format {} not supported yet", k.2) }) } c.x[0] = 1 }
unsafe fn release(c: &mut Ctx) { st(|s| if let Some(mut v) = s.voices.remove(&c.x[1]) { v.silence(&mut s.tail) }) }
unsafe fn volume(c: &mut Ctx) { let (g, a, b) = (f32::from_bits(c.v[0] as u32), c.x[2] as usize, c.x[3] as usize); voice(c.x[0], |v| if a < 2 && b < 2 { v.gain[a][b] = g }) }
unsafe fn valid(c: &mut Ctx) { c.x[0] = st(|s| s.voices.contains_key(&c.x[0])) as u64 }
unsafe fn append(c: &mut Ctx) {
    let p = c.x[1]; let w = Wave { ptr: p, data: *(p as *const u64), size: *((p + 8) as *const u64) as usize, start: *((p + 0x10) as *const i32) as i64, end: *((p + 0x14) as *const i32) as i64, looped: *((p + 0x18) as *const u8) != 0, last: *((p + 0x19) as *const u8) != 0 };
    c.x[0] = voice(c.x[0], |v| { let ok = v.queue.len() + v.done.len() < MAX_WAVES; if let Some(d) = v.dry.take() { log!("audio: a voice was silent for {} ms waiting for the game ({} ms blocks)", d.elapsed().as_millis(), (w.end - w.start) * 1000 / v.rate.max(1) as i64) } if ok { v.queue.push_back(w) } ok }) as u64
}
unsafe fn released(c: &mut Ctx) { c.x[0] = voice(c.x[0], |v| v.done.pop_front().unwrap_or(0)) }
unsafe fn count(c: &mut Ctx) { c.x[0] = voice(c.x[0], |v| v.queue.len() as u64) } // finished buffers no longer count, even if not collected
unsafe fn played(c: &mut Ctx) { c.x[0] = voice(c.x[0], |v| v.played as u64) }
unsafe fn set_state(c: &mut Ctx) { let s = c.x[1] as u32; voice(c.x[0], |v| v.set(s)) }
unsafe fn get_state(c: &mut Ctx) { c.x[0] = st(|s| s.voices.get(&c.x[0]).map_or(STOP, |v| v.state)) as u64 }
unsafe fn rate(c: &mut Ctx) { c.x[0] = voice(c.x[0], |v| v.rate) as u64 }
unsafe fn channels(c: &mut Ctx) { c.x[0] = voice(c.x[0], |v| v.channels) as u64 }
unsafe fn ignore(_: &mut Ctx) {}
unsafe fn pool_get(c: &mut Ctx) { st(|s| s.pools.insert(c.x[1], (c.x[2], false))); c.x[0] = 1 }
unsafe fn pool_free(c: &mut Ctx) { st(|s| s.pools.remove(&c.x[1])); }
unsafe fn pool_attach(c: &mut Ctx) { c.x[0] = st(|s| s.pools.get_mut(&c.x[0]).map(|p| p.1 = true).is_some()) as u64 }
unsafe fn pool_detach(c: &mut Ctx) { c.x[0] = st(|s| s.pools.get_mut(&c.x[0]).map(|p| p.1 = false).is_some()) as u64 }
unsafe fn pool_attached(c: &mut Ctx) { c.x[0] = st(|s| s.pools.get(&c.x[0]).is_some_and(|p| p.1)) as u64 }
unsafe fn pool_addr(c: &mut Ctx) { c.x[0] = st(|s| s.pools.get(&c.x[0]).map_or(0, |p| p.0)) }

pub static TABLE: &[(&str, crate::hle::Hle)] = &[
    ("_ZN2nn5audio26RequestUpdateAudioRendererENS0_19AudioRendererHandleEPKNS0_19AudioRendererConfigE", update),
    ("_ZN2nn5audio16AcquireVoiceSlotEPNS0_19AudioRendererConfigEPNS0_9VoiceTypeEiiNS0_12SampleFormatEiPKvm", acquire), ("_ZN2nn5audio16ReleaseVoiceSlotEPNS0_19AudioRendererConfigEPNS0_9VoiceTypeE", release),
    ("_ZN2nn5audio12IsVoiceValidEPKNS0_9VoiceTypeE", valid), ("_ZN2nn5audio16AppendWaveBufferEPNS0_9VoiceTypeEPKNS0_10WaveBufferE", append), ("_ZN2nn5audio21GetReleasedWaveBufferEPNS0_9VoiceTypeE", released),
    ("_ZN2nn5audio18GetWaveBufferCountEPKNS0_9VoiceTypeE", count), ("_ZN2nn5audio25GetVoicePlayedSampleCountEPKNS0_9VoiceTypeE", played),
    ("_ZN2nn5audio17SetVoicePlayStateEPNS0_9VoiceTypeENS1_9PlayStateE", set_state), ("_ZN2nn5audio17GetVoicePlayStateEPKNS0_9VoiceTypeE", get_state),
    ("_ZN2nn5audio18GetVoiceSampleRateEPKNS0_9VoiceTypeE", rate), ("_ZN2nn5audio20GetVoiceChannelCountEPKNS0_9VoiceTypeE", channels),
    ("_ZN2nn5audio17SetVoiceMixVolumeEPNS0_9VoiceTypeEPNS0_12FinalMixTypeEfii", volume), ("_ZN2nn5audio19SetVoiceDestinationEPNS0_19AudioRendererConfigEPNS0_9VoiceTypeEPNS0_12FinalMixTypeE", ignore),
    ("_ZN2nn5audio17AcquireMemoryPoolEPNS0_19AudioRendererConfigEPNS0_14MemoryPoolTypeEPvm", pool_get), ("_ZN2nn5audio17ReleaseMemoryPoolEPNS0_19AudioRendererConfigEPNS0_14MemoryPoolTypeE", pool_free),
    ("_ZN2nn5audio23RequestAttachMemoryPoolEPNS0_14MemoryPoolTypeE", pool_attach), ("_ZN2nn5audio23RequestDetachMemoryPoolEPNS0_14MemoryPoolTypeE", pool_detach),
    ("_ZN2nn5audio20IsMemoryPoolAttachedEPKNS0_14MemoryPoolTypeE", pool_attached), ("_ZN2nn5audio20GetMemoryPoolAddressEPKNS0_14MemoryPoolTypeE", pool_addr),
];

#[cfg(test)] mod tests {
    use super::*;
    fn w(ptr: u64, n: i64, looped: bool, last: bool) -> Wave { Wave { ptr, data: 0, size: 0, start: 0, end: n, looped, last } }
    fn pcm(ptr: u64, d: &[i16], ch: i64) -> Wave { Wave { data: d.as_ptr() as u64, size: d.len() * 2, ..w(ptr, d.len() as i64 / ch, false, false) } }
    fn v(q: Vec<Wave>) -> Voice { Voice { rate: 1000, channels: 1, queue: q.into(), gain: [[1.0, 0.0], [0.0, 1.0]], ..Default::default() } }
    fn play(v: &mut Voice, frames: usize) -> (Vec<[f32; 2]>, [f32; 2]) { let (mut o, mut t) = (vec![[0.0; 2]; frames], [0.0; 2]); unsafe { v.mix(&mut o, &mut t) } (o, t) }
    fn ms(v: &mut Voice, n: usize) { play(v, n * 48); }
    #[test] fn plays_in_order_and_returns_pointers() { let mut v = v(vec![w(1, 100, false, false), w(2, 100, false, false)]); ms(&mut v, 150); assert_eq!((v.done.clone().into(), v.pos, v.played), (vec![1], 50, 150)); ms(&mut v, 60); assert_eq!(v.done, [1, 2]); assert_eq!(v.played, 200) }
    #[test] fn end_of_stream_resets_count() { let mut v = v(vec![w(1, 100, false, true)]); ms(&mut v, 500); assert_eq!((v.played, v.queue.len()), (0, 0)) }
    #[test] fn loops_forever() { let mut v = v(vec![w(1, 100, true, false)]); ms(&mut v, 250); assert_eq!((v.pos, v.played, v.done.len()), (50, 250, 0)); ms(&mut v, 50); assert_eq!((v.pos, v.played), (0, 300)) }
    #[test] fn paused_holds_and_stop_flushes() { let mut v = v(vec![w(1, 100, false, false)]); v.state = 2; ms(&mut v, 1000); assert_eq!(v.queue.len(), 1); v.set(STOP); assert_eq!(v.done, [1]) }
    #[test] fn stereo_is_copied_exactly_across_buffers() { let (a, b) = ([16384, -16384, 8192, 0], [0, 8192]); let mut v = Voice { rate: RATE, channels: 2, ..v(vec![pcm(1, &a, 2), pcm(2, &b, 2)]) }; assert_eq!(play(&mut v, 4).0, [[0.5, -0.5], [0.25, 0.0], [0.0, 0.25], [0.0, 0.0]]); assert_eq!(v.done, [1, 2]) }
    #[test] fn lower_rate_is_blended() { let a = [0, 16384, 0]; let mut v = Voice { rate: RATE / 2, gain: [[1.0, 0.5], [0.0; 2]], ..v(vec![pcm(1, &a, 1)]) }; assert_eq!(play(&mut v, 4).0, [[0.0, 0.0], [0.25, 0.125], [0.5, 0.25], [0.25, 0.125]]) }
    #[test] fn volume_glides_and_cut_leaves_a_tail() { let a = [16384; 100]; let mut v = Voice { rate: RATE, ..v(vec![pcm(1, &a, 1)]) }; play(&mut v, 4); v.gain[0][0] = 0.0; assert_eq!(play(&mut v, 4).0.iter().map(|s| s[0]).collect::<Vec<_>>(), [0.375, 0.25, 0.125, 0.0]);
        v.gain[0][0] = 1.0; play(&mut v, 4); v.set(STOP); let (o, t) = play(&mut v, 4); assert_eq!((o[0], t), ([0.0; 2], [0.5, 0.0])) }
}
