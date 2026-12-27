//! WWP Recomp: translates the user's own copy of the game (`setup`), then is its launcher (`launcher`) and runs it.
//! Nothing of the game is in this program: the translated code is read from `gen/`, the data from the dump.
#![windows_subsystem = "windows"]
mod ahead; mod audio; mod config; mod gl; mod hle; mod input; mod joycon; mod kernel; mod launcher; mod lazy; mod nvn; mod pcm; mod perf; mod prof; mod render; mod savegame; mod setup; mod sound; mod ui; mod win;
use a64::{interp, nso::Nso, Ctx};
use std::{path::{Path, PathBuf}, sync::OnceLock};

/// What `translator` made: x86 code (position independent, mapped straight from code.bin), address map and hooked names.
struct Gen { code: u64, len: u64, map: Vec<u8>, hooks: String }
static GEN: OnceLock<Gen> = OnceLock::new();
fn gen() -> &'static Gen { GEN.get().unwrap() }
fn open_gen(d: &Path) -> Result<Gen, String> {
    if !setup::ready(d) { return Err("the game was not recompiled by this version yet: open WWP Recomp".into()) }
    let e = |e: std::io::Error| e.to_string(); let (code, len) = win::map_code(&d.join("code.bin")).ok_or("could not open code.bin")?;
    Ok(Gen { code, len, map: std::fs::read(d.join("map.bin")).map_err(e)?, hooks: std::fs::read_to_string(d.join("hooks.txt")).map_err(e)? })
}

pub struct Module { pub name: &'static str, pub base: u64, pub text: u64, pub ro: u64, pub data: u64, pub end: u64, pub syms: Vec<(u64, String)> }
pub struct World { pub mods: Vec<Module>, table: u64, span: u64, pub game: PathBuf, pub save: PathBuf, hooks: Vec<(&'static str, Option<hle::Hle>)> }
static WORLD: OnceLock<World> = OnceLock::new();
pub fn world() -> &'static World { WORLD.get().unwrap() }

#[macro_export]
macro_rules! log { ($($a:tt)*) => {{ use std::io::Write; let s = format!("[{:8.3}] {}\n", $crate::kernel::uptime(), format_args!($($a)*)); let _ = std::io::stderr().lock().write_all(s.as_bytes()); }} }

fn die(m: &str) -> ! { eprintln!("error: {m}"); std::process::exit(1) }
fn r32(o: usize) -> u32 { a64::nso::r32(&gen().map, o) as u32 }

fn load(game: PathBuf, save: PathBuf) -> World { unsafe {
    let names = ["rtld", "main", "subsdk0", "sdk"];
    let nsos: Vec<Nso> = names.iter().map(|n| Nso::load(&game.join("exefs").join(n)).unwrap_or_else(|e| die(&e.to_string()))).collect();
    let span: usize = nsos.iter().map(Nso::span).sum();
    if !kernel::reserve(span as u64) { die("no free address space") }
    let base = kernel::layout().code;
    if win::VirtualAlloc(base, span, win::COMMIT, win::RW) != base { die("out of memory") }
    let table = win::VirtualAlloc(0, span, win::RESERVE | win::COMMIT, win::RW);
    let (mut at, mut p, mut mods) = (0usize, 0usize, vec![]);
    for (n, name) in nsos.iter().zip(names) {
        let words = r32(p + 4) as usize;
        if gen().map[p + 8..p + 40] != n.build_id || r32(p) as usize != at { die(&format!("{name}: not the version that was translated")) }
        p += 40;
        std::ptr::copy_nonoverlapping(n.image.as_ptr(), (base as usize + at) as *mut u8, n.image.len());
        std::ptr::copy_nonoverlapping(gen().map[p..].as_ptr(), (table as usize + at) as *mut u8, words * 4);
        p += words * 4;
        let b = base + at as u64;
        let mut syms: Vec<_> = n.symbols().into_iter().filter(|s| s.defined && s.func).map(|s| (b + s.value, s.name)).collect(); syms.sort();
        mods.push(Module { name, base: b, text: b + n.text as u64, ro: b + n.ro.0 as u64, data: b + n.data.0 as u64, end: b + n.span() as u64, syms });
        at += n.span();
    }
    World { mods, table, span: span as u64, game, save, hooks: gen().hooks.lines().map(|n| (n, hle::find(n))).collect() }
} }

pub fn new_ctx(sp: u64, tls: u64) -> Box<Ctx> {
    let w = world(); let mut c = Ctx::new();
    c.sp = sp; c.tls = tls; c.base = kernel::layout().code; c.table = w.table; c.span = w.span; c.code = gen().code;
    c.h_interp = on_interp as *const () as usize; c.h_ext = on_ext as *const () as usize; c.h_svc = kernel::svc as *const () as usize; c.h_hle = on_hle as *const () as usize;
    c.set_nzcv(0); c
}
const EXIT: u64 = 0x5fff_ffff_fff0;
/// Run guest code until it returns to EXIT.
pub fn call(c: &mut Ctx, pc: u64) {
    let lr = c.x[30]; c.x[30] = EXIT;
    let f: extern "win64" fn(*mut Ctx, u64) = unsafe { std::mem::transmute(c.code + 128) };
    f(c, pc); c.x[30] = lr;
}
unsafe extern "win64" fn on_ext(c: *mut Ctx, to: u64) -> u64 {
    if to == EXIT { return 0 }
    if nvn::dispatch(&mut *c, to) { return (*c).x[30] }
    log!("jump to an invalid address {to:#x}"); report(&*c, 0); std::process::exit(3)
}
static TRACE: std::sync::LazyLock<Option<String>> = std::sync::LazyLock::new(|| std::env::var("GC_TRACE").ok());
static COUNTS: std::sync::Mutex<std::collections::BTreeMap<&'static str, u32>> = std::sync::Mutex::new(std::collections::BTreeMap::new());
/// Calls into replaced SDK functions since the previous call.
fn counts() { let g = std::mem::take(&mut *COUNTS.lock().unwrap()); if !g.is_empty() { let mut v: Vec<_> = g.into_iter().collect(); v.sort_by_key(|x| std::cmp::Reverse(x.1)); log!("calls in the last 5 s: {}", v.iter().map(|x| format!("{}={}", x.0.trim_start_matches("_ZN2nn"), x.1)).collect::<Vec<_>>().join(" ")) } }
unsafe extern "win64" fn on_hle(c: *mut Ctx, id: u32) {
    let (name, f) = &world().hooks[id as usize];
    if let Some(t) = &*TRACE { // GC_TRACE=text: log every call whose symbol contains it; GC_TRACE=* only counts
        let mut g = COUNTS.lock().unwrap(); *g.entry(name).or_default() += 1; drop(g);
        if t != "*" && name.contains(t.as_str()) { let c = &*c; log!("{name}({:x}, {:x}, {:x}) <- {} <- {}", c.x[0], c.x[1], c.x[2], place(c.x[30]), trace(c, 8).into_iter().map(place).collect::<Vec<_>>().join(" <- ")) }
    }
    match f { Some(f) => f(&mut *c), None => { hle::missing(name, &*c); (*c).x[0] = 0 } }
}
unsafe extern "win64" fn on_interp(c: *mut Ctx, w: u32, pc: u32) {
    let c = &mut *c;
    if interp::exec(c, w) || special(c, w) { return }
    log!("unknown instruction {w:08x}"); report(c, kernel::layout().code + pc as u64); std::process::exit(4)
}
unsafe fn special(c: &mut Ctx, w: u32) -> bool {
    use std::arch::x86_64::cmpxchg16b; use std::sync::atomic::Ordering::SeqCst;
    let (rt, rn, rt2, rs) = ((w & 31) as usize, (w >> 5 & 31) as usize, (w >> 10 & 31) as usize, (w >> 16 & 31) as usize);
    let get = |c: &Ctx, r: usize| if r == 31 { 0 } else { c.x[r] };
    if w & 0xfff00000 == 0xd5300000 {
        let v = match w >> 5 & 0x7fff { 0x5f00 => 19_200_000, 0x5f01 | 0x5f02 => kernel::ticks(), 0x5a10 => (c.nzcv() as u64) << 28, _ => return false };
        if rt != 31 { c.x[rt] = v } return true;
    }
    if w & 0xfffffc00 == 0xd51b4200 { c.set_nzcv((get(c, rt) >> 28) as u32); return true }
    if w & 0xbfa00000 == 0x88200000 { // LDXP / STXP
        let a = if rn == 31 { c.sp } else { c.x[rn] }; let q = w >> 30 & 1 != 0;
        if w >> 22 & 1 != 0 {
            let v = if q { cmpxchg16b(a as *mut u128, 0, 0, SeqCst, SeqCst) } else { *(a as *const u64) as u128 };
            c.excl_addr = a; c.excl_val = [v as u64, (v >> 64) as u64];
            let (x, y) = if q { (v as u64, (v >> 64) as u64) } else { (v as u32 as u64, v as u64 >> 32) };
            if rt != 31 { c.x[rt] = x } if rt2 != 31 { c.x[rt2] = y }
        } else {
            let old = c.excl_val[0] as u128 | (c.excl_val[1] as u128) << 64; let (x, y) = (get(c, rt), get(c, rt2));
            let ok = c.excl_addr == a && if q { cmpxchg16b(a as *mut u128, old, x as u128 | (y as u128) << 64, SeqCst, SeqCst) == old }
                else { (*(a as *const std::sync::atomic::AtomicU64)).compare_exchange(old as u64, x as u32 as u64 | y << 32, SeqCst, SeqCst).is_ok() };
            c.excl_addr = 0; if rs != 31 { c.x[rs] = !ok as u64 }
        }
        return true;
    }
    false
}
/// Call an SDK function by name with up to four integer arguments, preserving the caller's registers.
pub fn sdk(c: &mut Ctx, name: &str, args: &[u64]) -> u64 {
    let Some(a) = world().mods.iter().flat_map(|m| &m.syms).find(|s| s.1 == name).map(|s| s.0) else { log!("missing symbol: {name}"); return 1 };
    let x = c.x; c.x[..args.len()].copy_from_slice(args); call(c, a); let r = c.x[0]; c.x = x; r
}
pub fn place(a: u64) -> String {
    for m in &world().mods { if (m.base..m.end).contains(&a) {
        let i = m.syms.partition_point(|s| s.0 <= a);
        let near = if a < m.text && i > 0 && a - m.syms[i - 1].0 < 0x4000 { format!(" ({}+{:#x})", m.syms[i - 1].1, a - m.syms[i - 1].0) } else { String::new() };
        return format!("{}+{:#x}{near}", m.name, a - m.base);
    } }
    format!("{a:#x}")
}
pub fn report(c: &Ctx, pc: u64) {
    let mut s = format!("thread {} pc {}\n", kernel::tid(c), place(pc));
    for i in 0..31 { s += &format!("  x{i:<2}={:016x}{}", c.x[i], if i % 4 == 3 { "\n" } else { "" }) }
    s += &format!("  sp ={:016x}\n  stack:\n    {}\n", c.sp, place(c.x[30]));
    for a in trace(c, 24) { s += &format!("    {}\n", place(a)) }
    eprint!("{s}");
}
pub fn trace(c: &Ctx, n: usize) -> Vec<u64> {
    let (mut fp, mut r) = (c.x[29], vec![]);
    while r.len() < n && fp & 7 == 0 && kernel::mapped(fp, 16) { unsafe { let p = fp as *const u64; r.push(*p.add(1)); if *p <= fp { break } fp = *p } }
    r
}
/// Guest address of a translated host address, or 0.
pub fn guest_pc(host: u64) -> u64 { {
    let Gen { code: lo, len, map, .. } = gen(); if host < *lo || host >= lo + len { return 0 }
    let h = (host - lo) as u32; let (mut p, mut best) = (0, 0u32);
    while p < map.len() { let (b, n) = (r32(p), r32(p + 4) as usize); p += 40;
        let (mut l, mut r) = (0, n); while l < r { let m = (l + r) / 2; if r32(p + 4 * m) <= h { l = m + 1 } else { r = m } }
        if l > 0 { best = b + 4 * (l as u32 - 1) } if l < n { break } p += 4 * n }
    kernel::layout().code + best as u64
} }
unsafe extern "system" fn on_fault(e: *mut win::ExcPtrs) -> i32 {
    let r = &*(*e).rec; let (lo, hi) = GEN.get().map_or((0, 0), |g| (g.code, g.code + g.len));
    if r.code != 0xC0000005 && r.code != 0xC000001D && r.code != 0xC0000094 { return 0 }
    if r.code == 0xC0000005 && r.info[0] < 2 && lazy::fault(r.info[1], r.info[0] == 1) { return -1 }
    let reg = |o: usize| *((*e).ctx.add(o) as *const u64);
    if r.code == 0xC0000005 { eprintln!("memory fault: {} {:#x} (host {:#x})", ["read", "write"].get(r.info[0] as usize).unwrap_or(&"execute"), r.info[1], r.addr) } else { eprintln!("exception {:#x} at {:#x}", r.code, r.addr) }
    if (lo..hi).contains(&r.addr) {
        report(&*((reg(0x90) - 128) as *const Ctx), guest_pc(r.addr)); // rbx
    } else if let Some(c) = kernel::current() { eprintln!("inside the runtime"); report(&*c, 0) }
    std::process::exit(5)
}
/// Where `gen`, `save`, `cache` and the settings are: beside the program, or the project folder while it runs from `target/`.
pub fn home() -> PathBuf { std::env::current_exe().ok().and_then(|e| e.ancestors().find(|d| d.ends_with("target")).filter(|t| t.with_file_name("hooks.txt").is_file()).or(Some(&e)).and_then(Path::parent).map(PathBuf::from)).unwrap_or_else(|| PathBuf::from(".")) }
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let Some(first) = a.first() else { return launcher::run() };
    if first == "--controllers" { win::console(); return input::monitor() }
    if first == "--recompile" { // without the window: WWP Recomp --recompile <dump>
        win::console(); let d = a.get(1).map(PathBuf::from).unwrap_or_else(|| config::Config::load().game());
        match setup::recompile(&d, &home().join("gen"), &mut |p, s| println!("{:3}% {s}", (p * 100.0) as u32)) { Ok(()) => return, Err(e) => die(&e) }
    }
    if first == "--play" { let c = config::Config::load(); for (k, v) in c.env() { std::env::set_var(k, v) } return play(c.game(), None) }
    if a.first().is_some_and(|x| x == "--replay") { if let Err(e) = render::replay(&a[1], &a[2], a.get(3).and_then(|n| n.parse().ok()).unwrap_or(0)) { die(&e) } return }
    play(PathBuf::from(first), a.get(1).and_then(|s| s.parse().ok()))
}
/// Runs the game in `root`, for `limit` seconds at most.
fn play(root: PathBuf, limit: Option<u64>) {
    // The project folder is looked up from the .exe, so it can be moved. GC_SAVE points tests at another save folder.
    let home = home();
    let save = std::env::var_os("GC_SAVE").map(PathBuf::from).unwrap_or_else(|| home.join("save"));
    kernel::uptime(); ahead::start(); if GEN.set(open_gen(&home.join("gen")).unwrap_or_else(|e| die(&e))).is_err() { unreachable!() }
    if WORLD.set(load(root, save)).is_err() { unreachable!() }
    unsafe { win::AddVectoredExceptionHandler(1, on_fault); }
    let n = world().hooks.iter().filter(|h| h.1.is_some()).count();
    log!("modules loaded; {n} of {} intercepted functions implemented", world().hooks.len());
    for m in &world().mods { log!("  {:8} {:#x}..{:#x}", m.name, m.base, m.end) }
    if let Some(s) = limit { std::thread::spawn(move || { std::thread::sleep(std::time::Duration::from_secs(s.saturating_sub(5))); COUNTS.lock().unwrap().clear(); std::thread::sleep(std::time::Duration::from_secs(s.min(5))); counts(); log!("{s}s limit reached"); nvn::summary(); lazy::summary(); kernel::dump(); std::process::exit(0) }); }
    render::start(); input::start(); kernel::boot();
}
