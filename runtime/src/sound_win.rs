//! Sound output on Windows: WASAPI, shared mode.
use std::ffi::c_void;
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

pub struct Out { render: Com, client: Com, pub size: u32 }
impl Out {
    /// Starts with `fill` silent frames queued.
    pub unsafe fn open(fill: u32) -> Result<Out, String> {
        CoInitializeEx(std::ptr::null_mut(), 0);
        let mut p: P = std::ptr::null_mut(); let nil = std::ptr::null_mut();
        ok("CoCreateInstance", CoCreateInstance(&ENUMERATOR, nil, 1, &I_ENUMERATOR, &mut p))?; let en = Com(p);
        ok("GetDefaultAudioEndpoint", com!(en.0, 4, 0 => u32, 0 => u32, &mut p => *mut P))?; let dev = Com(p);
        ok("Activate", com!(dev.0, 3, &I_CLIENT => *const Guid, 1 => u32, nil => P, &mut p => *mut P))?; let client = Com(p);
        let f = WaveFormat { tag: 3, channels: 2, rate: 48000, bytes: 48000 * 8, align: 8, bits: 32, extra: 0 };
        // Windows converts to whatever rate and channel count the device is set to.
        ok("Initialize", com!(client.0, 3, 0 => u32, 0x8800_0000 => u32, 1_000_000 => i64, 0 => i64, &f => *const WaveFormat, nil => P))?;
        let mut size = 0; ok("GetBufferSize", com!(client.0, 4, &mut size => *mut u32))?;
        ok("GetService", com!(client.0, 14, &I_RENDER => *const Guid, &mut p => *mut P))?;
        let mut o = Out { render: Com(p), client, size }; o.write(&vec![[0.0; 2]; fill as usize])?; ok("Start", com!(o.client.0, 10))?; Ok(o)
    }
    pub unsafe fn queued(&mut self) -> Result<u32, String> { let mut n = 0; ok("GetCurrentPadding", com!(self.client.0, 6, &mut n => *mut u32))?; Ok(n) }
    pub unsafe fn write(&mut self, s: &[[f32; 2]]) -> Result<(), String> {
        let n = s.len().min((self.size - self.queued()?.min(self.size)) as usize); if n == 0 { return Ok(()) }
        let mut p: *mut [f32; 2] = std::ptr::null_mut(); ok("GetBuffer", com!(self.render.0, 3, n as u32 => u32, &mut p => *mut *mut [f32; 2]))?;
        std::ptr::copy_nonoverlapping(s.as_ptr(), p, n); ok("ReleaseBuffer", com!(self.render.0, 4, n as u32 => u32, 0 => u32))
    }
}

/// The calling thread must not wait for others.
pub unsafe fn priority() {
    let h = LoadLibraryA(b"avrt.dll\0".as_ptr()); let f = if h != 0 { GetProcAddress(h, b"AvSetMmThreadCharacteristicsA\0".as_ptr()) } else { 0 };
    if f != 0 { let f: unsafe extern "system" fn(*const u8, *mut u32) -> usize = std::mem::transmute(f); let mut i = 0; f(b"Pro Audio\0".as_ptr(), &mut i); }
}
/// Gaps do not change the queue: the engine of Windows has a fixed period.
pub const MOST: u32 = super::TARGET; pub const EXCESS: u32 = u32::MAX;
