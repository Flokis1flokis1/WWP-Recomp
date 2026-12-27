//! Sampling profiler for one guest thread (GC_PROF=<number>): prints the hottest guest functions/addresses.
use crate::{log, place};
use std::collections::HashMap;
#[cfg(windows)] #[link(name = "kernel32")]
extern "system" { fn OpenThread(a: u32, i: i32, id: u32) -> usize; fn GetCurrentThreadId() -> u32; fn SuspendThread(h: usize) -> u32; fn ResumeThread(h: usize) -> u32; fn GetThreadContext(h: usize, c: *mut u8) -> i32; }
#[cfg(windows)] #[repr(align(16))] struct Buf([u8; 1232]);
pub fn thread() -> usize { static T: std::sync::OnceLock<usize> = std::sync::OnceLock::new(); *T.get_or_init(|| std::env::var("GC_PROF").ok().and_then(|v| v.parse().ok()).unwrap_or(usize::MAX)) }
#[cfg(not(windows))] pub fn start() { if thread() != usize::MAX { log!("GC_PROF only works on Windows; on Linux, use perf") } let _ = (HashMap::<u64, u32>::new(), place, crate::guest_pc, crate::kernel::current_of); }
#[cfg(windows)] pub fn start() {
    if std::env::var_os("GC_PROF").is_none() { return }
    let id = unsafe { GetCurrentThreadId() };
    std::thread::spawn(move || unsafe {
        let h = OpenThread(0x1FFFFF, 0, id); let mut n: HashMap<u64, u32> = HashMap::new(); let mut total = 0;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(2));
            let mut b = Buf([0; 1232]); *(b.0.as_mut_ptr().add(0x30) as *mut u32) = 0x10000b;
            SuspendThread(h); GetThreadContext(h, b.0.as_mut_ptr()); let ctx = crate::kernel::current_of(thread()); let lr = ctx.map_or(0, |c| (*c).x[30]); ResumeThread(h);
            let rip = *(b.0.as_ptr().add(0xf8) as *const u64); let g = crate::guest_pc(rip);
            *n.entry(if g != 0 { g & !0x3f } else { lr | 1 }).or_default() += 1; total += 1;
            if total % 2000 == 0 { let mut v: Vec<_> = n.drain().collect(); v.sort_by_key(|x| std::cmp::Reverse(x.1)); let s: u32 = v.iter().map(|x| x.1).sum();
                log!("profile:"); for (a, c) in v.iter().take(12) { eprintln!("   {:4.1}% {}{}", *c as f64 * 100.0 / s as f64, if a & 1 == 1 { "runtime <- " } else { "" }, place(a & !1)) } }
        }
    });
}
