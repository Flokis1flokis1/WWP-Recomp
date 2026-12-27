//! Horizon kernel calls on top of Win32/std. One lock guards all kernel objects.
use crate::{call, log, new_ctx, place, report, win::*, world};
use a64::Ctx;
use std::{cell::Cell, collections::{BTreeMap, HashMap}, sync::{atomic::{AtomicU32, Ordering::SeqCst}, Condvar, Mutex, MutexGuard, OnceLock}, time::{Duration, Instant}};

/// Guest address-space layout, chosen once from whatever Windows has free.
pub struct Layout { pub code: u64, pub alias: (u64, u64), pub heap: (u64, u64), pub stack: (u64, u64), pub tls: u64 }
pub fn layout() -> &'static Layout { LAYOUT.get().unwrap() }
static LAYOUT: OnceLock<Layout> = OnceLock::new();
/// Reserve every region, sliding upwards in 4 GiB steps past occupied addresses. Must fit in 39 bits.
pub fn reserve(code: u64) -> bool {
    let mut at = 0x10_0000_0000u64;
    let mut take = |n: u64| -> Option<u64> { while at + n < 0x58_0000_0000 { let a = at; at += 0x1_0000_0000; if unsafe { VirtualAlloc(a, n as usize, RESERVE, RW) } == a { at = (a + n).next_multiple_of(0x1_0000_0000) + 0x1_0000_0000; return Some(a) } } None };
    let mut go = || Some(Layout { code: take(code)?, alias: (take(0x4_0000_0000)?, 0x4_0000_0000), heap: (take(0x2_0000_0000)?, 0x2_0000_0000), stack: (take(0x1_0000_0000)?, 0x1_0000_0000), tls: take(0x10_0000)? });
    go().is_some_and(|l| LAYOUT.set(l).is_ok())
}
const TOTAL_MEM: u64 = 0xCD50_0000;
const MAIN_STACK: u64 = 0x10_0000;
const WAITERS: u32 = 0x4000_0000;
pub const TIMEOUT: u64 = 0xEA01; const BAD_HANDLE: u64 = 0xE401; const NOT_FOUND: u64 = 0xF201;

pub enum Obj { Thread(usize), Event(usize), Shared(u64) }
struct Thread { entry: u64, arg: u64, sp: u64, prio: i32, core: i32, mask: u64, done: bool, started: bool, ctx: usize, wait: Wait, cancel: bool, handle: u32, name: String }
#[derive(Clone, Copy, PartialEq, Debug)] enum Wait { None, Mutex(u64, u32), Cond { cv: u64, mutex: u64, tag: u32 }, Addr(u64) }
#[derive(Default)] pub struct Kernel { objs: HashMap<u32, Obj>, next: u32, threads: Vec<Thread>, events: Vec<bool>, order: u64, queue: Vec<usize>, regions: BTreeMap<u64, (u64, u32, u32)>, heap: u64, shared: BTreeMap<u64, u64> }
static K: OnceLock<Mutex<Kernel>> = OnceLock::new(); static CV: Condvar = Condvar::new();
thread_local! { static CUR: Cell<(usize, usize)> = const { Cell::new((usize::MAX, 0)) }; }
type G = MutexGuard<'static, Kernel>;
fn k() -> G { K.get_or_init(Default::default).lock().unwrap() }
fn start() -> Instant { static S: OnceLock<Instant> = OnceLock::new(); *S.get_or_init(Instant::now) }
pub fn uptime() -> f64 { start().elapsed().as_secs_f64() }
pub fn ticks() -> u64 { (start().elapsed().as_nanos() * 12 / 625) as u64 + 19_200_000 }
pub fn tid(c: &Ctx) -> usize { c.thread }
pub fn current() -> Option<*const Ctx> { let c = CUR.get(); (c.1 != 0).then_some(c.1 as *const Ctx) }
pub fn current_of(t: usize) -> Option<*const Ctx> { let c = CTX0.load(SeqCst); (t == crate::prof::thread() && c != 0).then_some(c as *const Ctx) }
static CTX0: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
unsafe fn word(a: u64) -> &'static AtomicU32 { &*(a as *const AtomicU32) }

pub fn mapped(a: u64, n: u64) -> bool {
    let w = world(); if a >= layout().code && a + n <= w.mods.last().unwrap().end { return true }
    k().regions.range(..=a).next_back().is_some_and(|(b, r)| a + n <= b + r.0)
}
fn commit(a: u64, n: u64) -> bool { n == 0 || unsafe { VirtualAlloc(a, n as usize, COMMIT, RW) != 0 } }
impl Kernel {
    fn add(&mut self, o: Obj) -> u32 { self.next += 1; let h = 0x8000 + self.next; self.objs.insert(h, o); h }
    fn event(&mut self) -> (u32, usize) { self.events.push(false); let i = self.events.len() - 1; (self.add(Obj::Event(i)), i) }
    fn signaled(&self, h: u32) -> Option<bool> { Some(match self.objs.get(&h)? { Obj::Thread(t) => self.threads[*t].done, Obj::Event(e) => self.events[*e], Obj::Shared(_) => return None }) }
    /// Pass a user-space mutex to its oldest waiter.
    unsafe fn release(&mut self, addr: u64) {
        let mut it = self.queue.iter().copied().filter(|&t| matches!(self.threads[t].wait, Wait::Mutex(a, _) if a == addr));
        let (first, more) = (it.next(), it.next().is_some());
        match first { None => word(addr).store(0, SeqCst),
            Some(t) => { let Wait::Mutex(_, tag) = self.threads[t].wait else { unreachable!() };
                word(addr).store(tag | if more { WAITERS } else { 0 }, SeqCst); self.wake(t) } }
    }
    fn wake(&mut self, t: usize) { self.threads[t].wait = Wait::None; self.queue.retain(|&x| x != t) }
}
fn park(mut g: G, me: usize, w: Wait, ns: i64) -> (G, bool) {
    g.threads[me].wait = w; g.queue.push(me); CV.notify_all();
    let end = (ns >= 0).then(|| Instant::now() + Duration::from_nanos(ns as u64));
    while g.threads[me].wait != Wait::None {
        match end { None => g = CV.wait(g).unwrap(), Some(e) => { let n = Instant::now();
            if n >= e { if matches!(g.threads[me].wait, Wait::Mutex(..)) && !matches!(w, Wait::Mutex(..)) { g = CV.wait(g).unwrap(); continue } g.wake(me); return (g, false) }
            g = CV.wait_timeout(g, e - n).unwrap().0 } }
    }
    (g, true)
}
pub fn new_event() -> (u32, usize) { k().event() }
pub fn signal(e: usize) { k().events[e] = true; CV.notify_all(); }

fn query(g: &Kernel, a: u64) -> (u64, u64, u32, u32) {
    let w = world();
    for m in &w.mods { if (m.base..m.end).contains(&a) {
        let t = (m.text + 0xfff) & !0xfff; let r = m.data;
        return if a < t { (m.base, t - m.base, 3, 5) } else if a < r { (m.ro, r - m.ro, 3, 1) } else { (r, m.end - r, 4, 3) };
    } }
    if let Some((b, r)) = g.regions.range(..=a).next_back() { if a < b + r.0 { return (*b, r.0, r.1, r.2) } }
    let end = w.mods.last().unwrap().end;
    let lo = g.regions.range(..=a).next_back().map_or(0, |(b, r)| b + r.0).max(if a >= end { end } else { 0 });
    let hi = g.regions.range(a..).next().map_or(1 << 39, |(b, _)| *b).min(if a < layout().code { layout().code } else { 1 << 39 });
    if a >= 1 << 39 { return (1 << 39, (1u64 << 39).wrapping_neg(), 0x10, 0) }
    (lo, hi - lo, 0, 0)
}
fn new_thread(g: &mut Kernel, entry: u64, arg: u64, sp: u64, prio: i32, core: i32) -> u32 {
    let t = g.threads.len();
    g.threads.push(Thread { entry, arg, sp, prio, core: if core < 0 { 0 } else { core }, mask: if core < 0 { 7 } else { 1 << core }, done: false, started: false, ctx: 0, wait: Wait::None, cancel: false, handle: 0, name: String::new() });
    let h = g.add(Obj::Thread(t)); g.threads[t].handle = h; h
}
fn run_thread(t: usize, main: bool) {
    crate::lazy::join();
    let (mut c, entry) = { let mut g = k(); let th = &g.threads[t]; let (entry, arg, sp, h) = (th.entry, th.arg, th.sp, th.handle);
        let mut c = new_ctx(sp, layout().tls + 0x200 * t as u64); c.thread = t;
        if main { c.x[1] = h as u64 } else { c.x[0] = arg }
        g.threads[t].ctx = &*c as *const Ctx as usize; (c, entry) };
    CUR.set((t, &*c as *const Ctx as usize)); if t == crate::prof::thread() { CTX0.store(&*c as *const Ctx as usize, SeqCst); crate::prof::start() }
    call(&mut c, entry); exit_thread(t)
}
fn exit_thread(t: usize) -> ! { k().threads[t].done = true; CV.notify_all(); if t == 0 { log!("thread principal terminou"); std::process::exit(0) } unsafe { ExitThread(0) } }
pub fn boot() {
    let sp = layout().stack.0 + 0x1000_0000; commit(layout().tls, 0x10_0000); commit(sp - MAIN_STACK, MAIN_STACK);
    { let mut g = k(); g.regions.insert(layout().tls, (0x10_0000, 0xC, 3)); g.regions.insert(sp - MAIN_STACK, (MAIN_STACK, 0xB, 3)); new_thread(&mut g, layout().code, 0, sp, 44, 0); g.threads[0].name = "main".into(); }
    std::thread::Builder::new().stack_size(8 << 20).spawn(|| run_thread(0, true)).unwrap().join().unwrap();
}
pub fn dump() { let g = k(); for (i, t) in g.threads.iter().enumerate() { if t.started && !t.done || i == 0 {
    let c = unsafe { &*(t.ctx as *const Ctx) }; let w = t.wait; let tr = { let (mut fp, mut r) = (c.x[29], vec![place(c.x[30])]);
        for _ in 0..10 { if fp & 7 != 0 || !((layout().stack.0..layout().stack.0 + layout().stack.1).contains(&fp) || (layout().heap.0..layout().heap.0 + g.heap).contains(&fp) || (layout().code..world().mods[3].end).contains(&fp)) { break } unsafe { let p = fp as *const u64; r.push(place(*p.add(1))); if *p <= fp { break } fp = *p } } r };
    eprintln!("thread {i} {:?} priority={} core={} waiting={w:x?}\n    {}", t.name, t.prio, t.core, tr.join("\n    ")) } } }

pub unsafe extern "win64" fn svc(c: *mut Ctx, n: u32) {
    let c = &mut *c; let me = c.thread; let x = c.x; let mut res = 0u64;
    match n {
        0x01 => { let mut g = k(); if x[1] > layout().heap.1 || !commit(layout().heap.0, x[1]) { res = 0xD001 } else { if x[1] > 0 { g.regions.insert(layout().heap.0, (x[1], 5, 3)); } g.heap = x[1]; c.x[1] = layout().heap.0; drop(g); crate::lazy::start(layout().heap.0, x[1]) } }
        0x02 | 0x03 => {}
        0x04 => { let mut g = k(); if !commit(x[0], x[2]) { res = 0xD401 } else { std::ptr::copy_nonoverlapping(x[1] as *const u8, x[0] as *mut u8, x[2] as usize); g.regions.insert(x[0], (x[2], 0xB, 3)); } }
        0x05 => { let mut g = k(); std::ptr::copy_nonoverlapping(x[0] as *const u8, x[1] as *mut u8, x[2] as usize); g.regions.remove(&x[0]); VirtualFree(x[0], x[2] as usize, 0x4000); }
        0x06 => { let (b, s, ty, p) = query(&k(), x[2]); let o = x[0] as *mut u64; *o = b; *o.add(1) = s; *(o.add(2) as *mut [u32; 6]) = [ty, 0, p, 0, 0, 0]; c.x[1] = 0 }
        0x07 => { log!("the game called ExitProcess"); report(c, 0); std::process::exit(0) }
        0x08 => { let h = new_thread(&mut k(), x[1], x[2], x[3], x[4] as i32, x[5] as i32); c.x[1] = h as u64 }
        0x09 => { let mut g = k(); if let Some(&Obj::Thread(t)) = g.objs.get(&(x[0] as u32)) { g.threads[t].started = true; drop(g);
            std::thread::Builder::new().stack_size(2 << 20).spawn(move || run_thread(t, false)).unwrap(); } else { res = BAD_HANDLE } }
        0x0a => exit_thread(me),
        0x0b => { let ns = x[0] as i64; if ns <= 0 { std::thread::yield_now() } else { std::thread::sleep(Duration::from_nanos(ns as u64)) } return }
        0x0c..=0x0f => { let mut g = k(); let (h, set) = if n & 1 == 0 { (x[1], false) } else { (x[0], true) }; let h = if n == 0x0e { x[2] } else { h };
            let t = if h as u32 == 0xFFFF8000 { Some(me) } else if let Some(Obj::Thread(t)) = g.objs.get(&(h as u32)) { Some(*t) } else { None };
            match t { None => res = BAD_HANDLE, Some(t) => { let t = &mut g.threads[t]; match n { 0x0c => c.x[1] = t.prio as u64, 0x0d => t.prio = x[1] as i32, 0x0e => { c.x[1] = t.core as u64; c.x[2] = t.mask } _ => { if x[1] as i32 >= 0 { t.core = x[1] as i32 } t.mask = x[2] } } } } let _ = set; }
        0x10 => { c.x[0] = k().threads[me].core as u64; return }
        0x11 | 0x12 | 0x17 => { let mut g = k(); let e = if let Some(Obj::Event(e)) = g.objs.get(&(x[0] as u32)) { Some(*e) } else { None };
            match e { Some(e) => { if n == 0x17 && !g.events[e] { res = 0xFA01 } g.events[e] = n == 0x11; CV.notify_all(); } None => if n != 0x17 { res = BAD_HANDLE } } }
        0x13 => { let mut g = k(); let src = if let Some(Obj::Shared(a)) = g.objs.get(&(x[0] as u32)) { Some(*a) } else { None }; commit(x[1], x[2]); g.regions.insert(x[1], (x[2], 6, x[3] as u32)); if let Some(a) = src { if a != 0 { std::ptr::copy_nonoverlapping(a as *const u8, x[1] as *mut u8, x[2] as usize) } } }
        0x14 => { k().regions.remove(&x[1]); }
        0x15 | 0x50 => { let h = k().add(Obj::Shared(if n == 0x15 { x[1] } else { 0 })); c.x[1] = h as u64 }
        0x16 => { if k().objs.remove(&(x[0] as u32)).is_none() { res = BAD_HANDLE } }
        0x18 => { let hs = std::slice::from_raw_parts(x[1] as *const u32, x[2] as usize); let ns = x[3] as i64; let end = (ns >= 0).then(|| Instant::now() + Duration::from_nanos(ns as u64)); let mut g = k();
            res = loop {
                if std::mem::take(&mut g.threads[me].cancel) { break 0xEC01 }
                let mut r = None; for (i, h) in hs.iter().enumerate() { match g.signaled(*h) { None => { r = Some((BAD_HANDLE, i)); break } Some(true) => { r = Some((0, i)); break } _ => {} } }
                if let Some((r, i)) = r { c.x[1] = i as u64; break r }
                match end { None => g = CV.wait(g).unwrap(), Some(e) => { let n = Instant::now(); if n >= e { break TIMEOUT } g = CV.wait_timeout(g, e - n).unwrap().0 } }
            } }
        0x19 => { let mut g = k(); if let Some(&Obj::Thread(t)) = g.objs.get(&(x[0] as u32)) { g.threads[t].cancel = true; CV.notify_all(); } else { res = BAD_HANDLE } }
        0x1a => { let g = k(); if word(x[1]).load(SeqCst) == x[0] as u32 | WAITERS { let _ = park(g, me, Wait::Mutex(x[1], x[2] as u32), -1); } }
        0x1b => { k().release(x[0]); CV.notify_all(); }
        0x1c => { let mut g = k(); g.release(x[0]); word(x[1]).store(1, SeqCst); if !park(g, me, Wait::Cond { cv: x[1], mutex: x[0], tag: x[2] as u32 }, x[3] as i64).1 { res = TIMEOUT } }
        0x1d => { let mut g = k(); let mut left = x[1] as i32; let all: Vec<usize> = g.queue.clone();
            for t in all { if left == 0 { break } if let Wait::Cond { cv, mutex, tag } = g.threads[t].wait { if cv == x[0] {
                left = left.wrapping_sub(1); let m = word(mutex);
                loop { let v = m.load(SeqCst);
                    if v == 0 { if m.compare_exchange(0, tag, SeqCst, SeqCst).is_ok() { g.wake(t); break } }
                    else if m.compare_exchange(v, v | WAITERS, SeqCst, SeqCst).is_ok() { g.wake(t); g.threads[t].wait = Wait::Mutex(mutex, tag); g.queue.push(t); break } }
            } } }
            if !g.queue.iter().any(|&t| matches!(g.threads[t].wait, Wait::Cond { cv, .. } if cv == x[0])) { word(x[0]).store(0, SeqCst) }
            CV.notify_all(); return }
        0x1f => { let s = std::ffi::CStr::from_ptr(x[1] as *const i8).to_string_lossy(); log!("ConnectToNamedPort({s}) refused: service without a replacement"); for a in crate::trace(c, 8) { eprintln!("      {}", place(a)) } if std::env::var_os("GC_CONTINUE").is_none() { std::process::exit(8) } res = NOT_FOUND }
        0x21 | 0x22 => { log!("SendSyncRequest without a service"); res = BAD_HANDLE }
        0x24 => c.x[1] = 0x51, 0x25 => { let g = k(); c.x[1] = if x[1] as u32 == 0xFFFF8000 { me as u64 + 1 } else if let Some(Obj::Thread(t)) = g.objs.get(&(x[1] as u32)) { *t as u64 + 1 } else { res = BAD_HANDLE; 0 } }
        0x26 => { log!("svcBreak reason={:#x} info={:#x} size={:#x}", x[0], x[1], x[2]); report(c, 0); std::process::exit(6) }
        0x27 => { let s = std::slice::from_raw_parts(x[0] as *const u8, x[1] as usize); log!("debug: {}", String::from_utf8_lossy(s).trim_end()) }
        0x29 => { let w = world(); c.x[1] = match (x[1], x[3]) { (0, _) => 7, (1, _) => 0xffff_ffff_f000_0000, (2, _) => layout().alias.0, (3, _) => layout().alias.1, (4, _) => layout().heap.0, (5, _) => layout().heap.1, (6, _) => TOTAL_MEM, (7, _) => w.mods[3].end - layout().code + MAIN_STACK + k().heap,
            (8, _) => 0, (9, _) => 0, (10, _) => 0, (11, i) => 0x9E37_79B9_7F4A_7C15u64.wrapping_mul(i + 1), (12, _) => 0x800_0000, (13, _) => (1 << 39) - 0x800_0000, (14, _) => layout().stack.0, (15, _) => layout().stack.1, (16 | 17, _) => 0, (18, _) => 0x0100EB500D92E000, (20, _) => 0, (21, _) => TOTAL_MEM, (22, _) => 0x1000_0000,
            (t, s) => { log!("GetInfo({t},{s}) unknown"); res = 0xF001; 0 } } }
        0x2c => { let mut g = k(); if commit(x[0], x[1]) { g.regions.insert(x[0], (x[1], 5, 3)); } else { res = 0xD001 } }
        0x2d => { k().regions.remove(&x[0]); }
        0x34 => { let g = k(); let a = word(x[0]); let v = x[2] as i32; let cur = a.load(SeqCst) as i32;
            let ok = match x[1] { 0 => cur < v, 1 => cur < v && a.compare_exchange(cur as u32, cur as u32 - 1, SeqCst, SeqCst).is_ok(), _ => cur == v };
            if !ok { res = 0xFA01 } else if x[3] == 0 || !park(g, me, Wait::Addr(x[0]), x[3] as i64).1 { res = TIMEOUT } }
        0x35 => { let mut g = k(); let a = word(x[0]); let ws: Vec<usize> = g.queue.iter().copied().filter(|&t| g.threads[t].wait == Wait::Addr(x[0])).collect(); let cnt = x[3] as i32; let take = if cnt <= 0 { ws.len() } else { ws.len().min(cnt as usize) };
            let new = match x[1] { 0 => None, 1 => Some(x[2] as u32 + 1), _ => Some(if ws.is_empty() { x[2] as u32 + 1 } else if ws.len() <= take { x[2] as u32 - 1 } else { x[2] as u32 }) };
            if new.is_some_and(|v| a.compare_exchange(x[2] as u32, v, SeqCst, SeqCst).is_err()) { res = 0xFA01 } else { for t in &ws[..take] { g.wake(*t) } CV.notify_all(); } }
        0x45 => { let mut g = k(); let (h, e) = g.event(); let r = g.add(Obj::Event(e)); c.x[1] = h as u64; c.x[2] = r as u64 }
        0x28 | 0x2a | 0x2b | 0x36 | 0x32 => {}
        _ => { log!("svc {n:#x} not implemented"); report(c, 0); std::process::exit(7) }
    }
    c.x[0] = res;
}
