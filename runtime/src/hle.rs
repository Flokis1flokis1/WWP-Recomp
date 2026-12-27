//! Replacements for SDK service functions, looked up by symbol name.
use crate::{kernel, log, place, world};
use a64::Ctx;
use std::{collections::HashMap, fs::{self, File}, io::{Read, Seek, SeekFrom, Write}, path::PathBuf, sync::Mutex};
pub type Hle = unsafe fn(&mut Ctx);

pub fn missing(name: &str, c: &Ctx) {
    static SEEN: Mutex<Option<HashMap<String, u32>>> = Mutex::new(None);
    let mut g = SEEN.lock().unwrap(); let n = g.get_or_insert_with(HashMap::new).entry(name.into()).or_default(); *n += 1;
    if *n == 1 { log!("not implemented: {name} <- {}", place(c.x[30])) }
}
unsafe fn cs(p: u64) -> String { std::ffi::CStr::from_ptr(p as *const i8).to_string_lossy().into_owned() }
unsafe fn w32(p: u64, v: u32) { *(p as *mut u32) = v } unsafe fn w64(p: u64, v: u64) { *(p as *mut u64) = v }
unsafe fn zero(c: &mut Ctx) { c.x[0] = 0 } unsafe fn one(c: &mut Ctx) { c.x[0] = 1 }

const NOT_FOUND: u64 = 0x202; const EXISTS: u64 = 0x402;
#[derive(Default)] struct Fs { mounts: Option<HashMap<String, PathBuf>>, files: Vec<Option<(File, bool)>>, dirs: Vec<Vec<(String, bool, u64)>> }
static FS: Mutex<Fs> = Mutex::new(Fs { mounts: None, files: vec![], dirs: vec![] });
fn mount(n: String, p: PathBuf) { log!("fs: mount {n}: at {}", p.display()); FS.lock().unwrap().mounts.get_or_insert_with(HashMap::new).insert(n, p); }
fn resolve(p: &str) -> Option<PathBuf> {
    let (m, r) = p.split_once(':')?; let base = FS.lock().unwrap().mounts.as_ref()?.get(m)?.clone();
    let mut o = base; for s in r.split(['/', '\\']) { match s { "" | "." => {} ".." => return None, s if s.contains(':') => return None, s => o.push(s) } } Some(o)
}
/// Same as `resolve`, but refuses anything inside the user's game dump.
fn resolve_w(p: &str) -> Option<PathBuf> { resolve(p).filter(|q| !q.starts_with(&world().game)) }
unsafe fn mount_rom(c: &mut Ctx) { mount(cs(c.x[0]), world().game.join("romfs")); c.x[0] = 0 }
unsafe fn cache_size(c: &mut Ctx) { w64(c.x[0], 0x1000); c.x[0] = 0 }
unsafe fn mount_save(c: &mut Ctx) { let p = world().save.clone(); let _ = fs::create_dir_all(&p); mount(cs(c.x[0]), p); c.x[0] = 0 }
unsafe fn open_file(c: &mut Ctx) {
    let p = cs(c.x[1]); let write = c.x[2] & 2 != 0;
    let f = if write { resolve_w(&p) } else { resolve(&p) }.filter(|p| p.is_file()).and_then(|p| Some((File::options().read(true).write(write).open(&p).ok()?, !write && p.starts_with(&world().game))));
    if let (Some((_, true)), Some(p)) = (&f, resolve(&p)) { crate::ahead::used(&p) }
    static SEEN: Mutex<Vec<String>> = Mutex::new(vec![]); { let mut g = SEEN.lock().unwrap(); if !g.contains(&p) { log!("fs: open {p}{}", if f.is_some() { "" } else { " -> not found" }); g.push(p) } }
    c.x[0] = match f { None => NOT_FOUND, Some(f) => { let mut g = FS.lock().unwrap(); g.files.push(Some(f)); w64(c.x[0], g.files.len() as u64); 0 } }
}
fn with<R>(h: u64, f: impl FnOnce(&mut File) -> R) -> Option<R> { FS.lock().unwrap().files.get_mut((h as usize).wrapping_sub(1))?.as_mut().map(|x| f(&mut x.0)) }
unsafe fn close_file(c: &mut Ctx) { if let Some(f) = FS.lock().unwrap().files.get_mut((c.x[0] as usize).wrapping_sub(1)) { *f = None } }
unsafe fn file_size(c: &mut Ctx) { let s = with(c.x[1], |f| f.metadata().map(|m| m.len()).unwrap_or(0)); w64(c.x[0], s.unwrap_or(0)); c.x[0] = if s.is_some() { 0 } else { NOT_FOUND } }
unsafe fn read_at(h: u64, off: u64, p: u64, n: u64) -> Option<usize> {
    crate::lazy::settle(p, n); let b = std::slice::from_raw_parts_mut(p as *mut u8, n as usize);
    let r = with(h, |f| { f.seek(SeekFrom::Start(off)).ok()?; let mut k = 0; while k < b.len() { match f.read(&mut b[k..]) { Ok(0) => break, Ok(r) => k += r, Err(_) => return None } } Some(k) })??;
    if n >= crate::lazy::MIN { if let Some(Some((f, true))) = FS.lock().unwrap().files.get((h as usize).wrapping_sub(1)) { crate::lazy::from_file(p, r as u64, f, off) } } Some(r)
}
unsafe fn read_file(c: &mut Ctx) { let r = read_at(c.x[0], c.x[1], c.x[2], c.x[3]); c.x[0] = if r == Some(c.x[3] as usize) { 0 } else { 0x2EE402 & 0xfffff } }
unsafe fn read_file_n(c: &mut Ctx) { let r = read_at(c.x[1], c.x[2], c.x[3], c.x[4]); w64(c.x[0], r.unwrap_or(0) as u64); c.x[0] = if r.is_some() { 0 } else { NOT_FOUND } }
unsafe fn write_file(c: &mut Ctx) { crate::lazy::settle(c.x[2], c.x[3]); let b = std::slice::from_raw_parts(c.x[2] as *const u8, c.x[3] as usize); let r = with(c.x[0], |f| f.seek(SeekFrom::Start(c.x[1])).and_then(|_| f.write_all(b)).is_ok()); c.x[0] = if r == Some(true) { 0 } else { NOT_FOUND } }
unsafe fn set_size(c: &mut Ctx) { let r = with(c.x[0], |f| f.set_len(c.x[1]).is_ok()); c.x[0] = if r == Some(true) { 0 } else { NOT_FOUND } }
unsafe fn create_file(c: &mut Ctx) { let p = cs(c.x[0]); c.x[0] = match resolve_w(&p) { None => NOT_FOUND, Some(q) if q.exists() => EXISTS, Some(q) => match File::create(q).and_then(|f| f.set_len(c.x[1])) { Ok(_) => 0, Err(_) => NOT_FOUND } } }
unsafe fn create_dir(c: &mut Ctx) { c.x[0] = match resolve_w(&cs(c.x[0])) { None => NOT_FOUND, Some(q) if q.exists() => EXISTS, Some(q) => if fs::create_dir(q).is_ok() { 0 } else { NOT_FOUND } } }
unsafe fn entry_type(c: &mut Ctx) { let q = resolve(&cs(c.x[1])).filter(|p| p.exists()); c.x[0] = match q { None => NOT_FOUND, Some(q) => { w32(c.x[0], q.is_file() as u32); 0 } } }
unsafe fn open_dir(c: &mut Ctx) { let mode = c.x[2]; let v = resolve(&cs(c.x[1])).and_then(|p| fs::read_dir(p).ok()).map(|d| d.flatten().filter_map(|e| { let m = e.metadata().ok()?; (mode & if m.is_dir() { 1 } else { 2 } != 0).then(|| (e.file_name().to_string_lossy().into_owned(), m.is_file(), m.len())) }).collect::<Vec<_>>());
    c.x[0] = match v { None => NOT_FOUND, Some(v) => { let mut g = FS.lock().unwrap(); g.dirs.push(v); w64(c.x[0], g.dirs.len() as u64); 0 } } }
unsafe fn dir_count(c: &mut Ctx) { let n = FS.lock().unwrap().dirs.get((c.x[1] as usize).wrapping_sub(1)).map_or(0, |d| d.len()); w64(c.x[0], n as u64); c.x[0] = 0 }
unsafe fn read_dir(c: &mut Ctx) { let mut g = FS.lock().unwrap(); let mut n = 0; if let Some(d) = g.dirs.get_mut((c.x[2] as usize).wrapping_sub(1)) { while n < c.x[3] && !d.is_empty() { let e = d.remove(0); let p = (c.x[1] + n * 0x310) as *mut u8; std::ptr::write_bytes(p, 0, 0x310);
        let b = e.0.as_bytes(); std::ptr::copy_nonoverlapping(b.as_ptr(), p, b.len().min(0x300)); *p.add(0x304) = e.1 as u8; *(p.add(0x308) as *mut u64) = e.2; n += 1 } } w64(c.x[0], n); c.x[0] = 0 }

unsafe fn now(c: &mut Ctx) { w64(c.x[0], std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()); c.x[0] = 0 }
/// SYSTEMTIME: year, month, weekday (0 = Sunday), day, hour, minute, second, ms.
type SysTime = [u16; 8];
#[link(name = "kernel32")] extern "system" { fn FileTimeToSystemTime(f: *const u64, s: *mut SysTime) -> i32; fn SystemTimeToFileTime(s: *const SysTime, f: *mut u64) -> i32; fn SystemTimeToTzSpecificLocalTime(z: *const u8, u: *const SysTime, l: *mut SysTime) -> i32; }
const UNIX: u64 = 11_644_473_600; // seconds from 1601 to 1970
fn utc(t: i64) -> SysTime { let f = (t.max(0) as u64).min(1 << 35).wrapping_add(UNIX) * 10_000_000; let mut s = [0; 8]; unsafe { FileTimeToSystemTime(&f, &mut s) }; s }
fn unix(s: &SysTime) -> i64 { let mut f = 0; unsafe { SystemTimeToFileTime(s, &mut f) }; (f / 10_000_000) as i64 - UNIX as i64 }
/// nn::time::CalendarTime: i16 year, then month, day, hour, minute, second as i8.
fn calendar(s: &SysTime) -> [u8; 8] { let y = s[0].to_le_bytes(); [y[0], y[1], s[1] as u8, s[3] as u8, s[4] as u8, s[5] as u8, s[6] as u8, 0] }
/// PosixTime -> the PC's local time. CalendarAdditionalInfo (may be null): weekday, day of the year, zone name[8], DST, UTC offset.
unsafe fn to_calendar(c: &mut Ctx) {
    let t = (*(c.x[2] as *const i64)).clamp(0, 1 << 35); let u = utc(t); let mut l = u; SystemTimeToTzSpecificLocalTime(std::ptr::null(), &u, &mut l);
    *(c.x[0] as *mut [u8; 8]) = calendar(&l);
    if c.x[1] != 0 { let i = c.x[1]; std::ptr::write_bytes(i as *mut u8, 0, 24); w32(i, l[2] as u32); w32(i + 4, ((unix(&l) - unix(&[l[0], 1, 0, 1, 0, 0, 0, 0])) / 86400) as u32); *((i + 8) as *mut [u8; 3]) = *b"LOC"; w32(i + 20, (unix(&l) - t) as i32 as u32) }
    c.x[0] = 0
}
unsafe fn language(c: &mut Ctx) { c.x[0] = lang((std::env::var("GC_LANG").as_deref() != Ok("ja")) as u32) }
unsafe fn version(c: &mut Ctx) { std::ptr::copy_nonoverlapping(b"1.0.22\0\0\0\0\0\0\0\0\0\0".as_ptr(), c.x[0] as *mut u8, 16) }

unsafe fn abort_impl(c: &mut Ctx) {
    log!("nn::diag::Abort: {} in {} ({}:{})", if c.x[0] != 0 { cs(c.x[0]) } else { String::new() }, if c.x[1] != 0 { cs(c.x[1]) } else { String::new() }, if c.x[2] != 0 { cs(c.x[2]) } else { String::new() }, c.x[3] as u32);
    if crate::kernel::mapped(c.x[4], 4) { let r = *(c.x[4] as *const u32); log!("  Result {:04}-{:04}", 2000 + (r & 0x1ff), r >> 9 & 0x1fff) }
    crate::report(c, 0); std::process::exit(9)
}

const LANGS: [&str; 18] = ["ja", "en-US", "fr", "de", "it", "es", "zh-CN", "ko", "nl", "pt", "ru", "zh-TW", "en-GB", "fr-CA", "es-419", "zh-Hans", "zh-Hant", "pt-BR"];
fn lang(i: u32) -> u64 { let mut b = [0; 8]; if let Some(s) = LANGS.get(i as usize) { b[..s.len()].copy_from_slice(s.as_bytes()) } u64::from_le_bytes(b) }
unsafe fn lang_make(c: &mut Ctx) { c.x[0] = lang(c.x[0] as u32) }
unsafe fn lang_eq_cl(c: &mut Ctx) { c.x[0] = (*(c.x[0] as *const u64) == lang(*(c.x[1] as *const u32))) as u64 }
unsafe fn lang_eq_lc(c: &mut Ctx) { c.x[0] = (*(c.x[1] as *const u64) == lang(*(c.x[0] as *const u32))) as u64 }
unsafe fn lang_ne_cl(c: &mut Ctx) { lang_eq_cl(c); c.x[0] ^= 1 }
unsafe fn lang_ne_lc(c: &mut Ctx) { lang_eq_lc(c); c.x[0] ^= 1 }

// One local user.
unsafe fn uid(p: u64) { w64(p, 1); w64(p + 8, 1) }
unsafe fn list_users(c: &mut Ctx) { let n = (c.x[2] as u32).min(1); if n > 0 { uid(c.x[1]) } w32(c.x[0], n); c.x[0] = 0 }
unsafe fn open_user(c: &mut Ctx) { uid(c.x[0]); w64(c.x[0] + 16, 1); c.x[0] = 1 }
unsafe fn user_id(c: &mut Ctx) { uid(c.x[0]); c.x[0] = 0 }
/// The console account's name; GC_NAME overrides it. The buffer holds 32 bytes of UTF-8 plus the terminator.
pub const NAME: &str = "Player";
pub fn fit(n: &str) -> &str { let mut k = n.len().min(32); while !n.is_char_boundary(k) { k -= 1 } &n[..k] }
unsafe fn nickname(c: &mut Ctx) { let n = std::env::var("GC_NAME").unwrap_or_else(|_| NAME.into()); let n = fit(&n); let p = c.x[0] as *mut u8; std::ptr::write_bytes(p, 0, 33); std::ptr::copy_nonoverlapping(n.as_ptr(), p, n.len()); c.x[0] = 0 }
unsafe fn out_true(c: &mut Ctx) { *(c.x[0] as *mut u8) = 1; c.x[0] = 0 }
unsafe fn out_false(c: &mut Ctx) { *(c.x[0] as *mut u8) = 0; c.x[0] = 0 }

// Display objects are opaque tokens until there is a renderer.
unsafe fn token(c: &mut Ctx) { w64(c.x[0], 0x5650_0000 | c.x[1] & 0xffff); c.x[0] = 0 }

// Idle controller on player 1.
unsafe fn npad_style(c: &mut Ctx) { c.x[0] = (*(c.x[0] as *const u32) == 0) as u64 }
unsafe fn npad_state(c: &mut Ctx) {
    let (o, id) = (c.x[0], *(c.x[1] as *const u32)); std::ptr::write_bytes(o as *mut u8, 0, 0x28); let (n, p) = crate::input::state(); w64(o, n);
    if id == 0 { w64(o + 8, p.buttons); *((o + 0x10) as *mut [[i32; 2]; 2]) = [p.l, p.r]; w32(o + 0x20, 1) }
}
/// Controller applet: answer "one player, player 1" without showing anything.
unsafe fn controller_support(c: &mut Ctx) { if c.x[0] != 0 { w32(c.x[0], 1); w32(c.x[0] + 4, 0) } c.x[0] = 0 }

/// Create a kernel event and bind it to a guest SystemEventType (autoclear).
unsafe fn bind_event(c: &mut Ctx, ev: u64) -> usize {
    let (h, e) = kernel::new_event();
    crate::sdk(c, "_ZN2nn2os33AttachReadableHandleToSystemEventEPNS0_15SystemEventTypeEjbNS0_14EventClearModeE", &[ev, h as u64, 0, 1]); e
}
unsafe fn aoc_event(c: &mut Ctx) { bind_event(c, c.x[0]); }
/// Add-on contents of the dump: `dlc/<title id>/romfs`, as (index, folder), by index.
const AOC_BASE: u64 = 0x0100_EB50_0D92_F000;
fn aoc_index(name: &str) -> Option<i32> { let id = u64::from_str_radix(name, 16).ok().filter(|_| name.len() == 16)?; (1..0x1000).contains(&id.wrapping_sub(AOC_BASE)).then(|| (id - AOC_BASE) as i32) }
fn aocs() -> &'static [(i32, PathBuf)] {
    static L: std::sync::OnceLock<Vec<(i32, PathBuf)>> = std::sync::OnceLock::new();
    L.get_or_init(|| {
        if std::env::var("GC_DLC").is_ok_and(|v| v == "0") { return vec![] }
        let mut v: Vec<_> = fs::read_dir(world().game.join("dlc")).into_iter().flatten().flatten()
            .filter_map(|e| Some((aoc_index(e.file_name().to_str()?)?, e.path().join("romfs")))).filter(|e| e.1.is_dir()).collect();
        v.sort(); log!("dlc: {} found", v.len()); v
    })
}
unsafe fn aoc_count(c: &mut Ctx) { c.x[0] = aocs().len() as u64 }
unsafe fn aoc_list(c: &mut Ctx) {
    let (out, skip, max) = (c.x[0], (c.x[1] as i32).max(0) as usize, (c.x[2] as i32).max(0) as usize); let mut n = 0;
    for (i, _) in aocs().iter().skip(skip).take(max) { w32(out + n * 4, *i as u32); n += 1 }
    c.x[0] = n
}
unsafe fn mount_aoc(c: &mut Ctx) { let i = c.x[1] as i32; c.x[0] = match aocs().iter().find(|e| e.0 == i) { Some(e) => { mount(cs(c.x[0]), e.1.clone()); 0 } None => NOT_FOUND } }

// Audio renderer: one 5 ms frame per tick, see `sound`.
unsafe fn audio_work(c: &mut Ctx) { c.x[0] = 0x10_0000 }
unsafe fn audio_open(c: &mut Ctx) {
    let (h, ev) = (c.x[0], c.x[1]); w64(h, 1); w64(h + 8, 0);
    let e = (ev != 0).then(|| bind_event(c, ev)); crate::sound::start(e);
    c.x[0] = 0
}

/// Exact symbol, or a prefix up to the parameter list.
static TABLE: &[(&str, Hle)] = &[
    ("_ZN2nn4diag6detail9AbortImplEPKcS3_S3_i", abort_impl), ("_ZN2nn4diag6detail9AbortImplEPKcS3_S3_iPKNS_6ResultES3_z", abort_impl),
    ("memcpy", crate::pcm::memcpy), ("main+0x1f050", crate::pcm::decode),
    ("_ZN2nn2fs8MountRomEPKcPvm", mount_rom), ("_ZN2nn2fs22QueryMountRomCacheSizeEPm", cache_size), ("_ZN2nn2fs31QueryMountAddOnContentCacheSizeEPmi", cache_size),
    ("_ZN2nn2fs13MountSaveDataEPKcRKNS_7account3UidE", mount_save), ("_ZN2nn2fs14EnsureSaveDataERKNS_7account3UidE", zero), ("_ZN2nn2fs18IsSaveDataExistingERKNS_7account3UidE", one),
    ("_ZN2nn2fs8OpenFileEPNS0_10FileHandleEPKci", open_file), ("_ZN2nn2fs9CloseFileENS0_10FileHandleE", close_file), ("_ZN2nn2fs11GetFileSizeEPlNS0_10FileHandleE", file_size),
    ("_ZN2nn2fs8ReadFileENS0_10FileHandleElPvm", read_file), ("_ZN2nn2fs8ReadFileEPmNS0_10FileHandleElPvm", read_file_n), ("_ZN2nn2fs9WriteFileENS0_10FileHandleElPKvmRKNS0_11WriteOptionE", write_file),
    ("_ZN2nn2fs11SetFileSizeENS0_10FileHandleEl", set_size), ("_ZN2nn2fs10CreateFileEPKcl", create_file), ("_ZN2nn2fs15CreateDirectoryEPKc", create_dir), ("_ZN2nn2fs12GetEntryTypeEPNS0_18DirectoryEntryTypeEPKc", entry_type),
    ("_ZN2nn2fs13OpenDirectoryEPNS0_15DirectoryHandleEPKci", open_dir), ("_ZN2nn2fs24GetDirectoryEntryCountEPlNS0_15DirectoryHandleE", dir_count), ("_ZN2nn2fs22GetDirectoryEntryCountEPlNS0_15DirectoryHandleE", dir_count), ("_ZN2nn2fs13ReadDirectoryEPlPNS0_14DirectoryEntryENS0_15DirectoryHandleEl", read_dir),
    ("_ZN2nn2fs14CloseDirectoryENS0_15DirectoryHandleE", zero), ("_ZN2nn2fs6CommitEPKc", zero), ("_ZN2nn2fs7UnmountEPKc", zero),
    ("_ZN2nn3aoc31GetAddOnContentListChangedEventEPNS_2os11SystemEventE", aoc_event), ("_ZN2nn5audio30GetAudioRendererWorkBufferSizeERKNS0_22AudioRendererParameterE", audio_work),
    ("_ZN2nn5audio17OpenAudioRendererEPNS0_19AudioRendererHandleEPNS_2os11SystemEventERKNS0_22AudioRendererParameterEPvm", audio_open), ("_ZN2nn5audio18StartAudioRendererENS0_19AudioRendererHandleE", zero),
    ("nvnBootstrapLoader", crate::nvn::bootstrap),
    ("_ZN2nn8settings12LanguageCode4MakeENS0_8LanguageE", lang_make), ("_ZN2nn8settingseqERKNS0_12LanguageCodeERKNS0_8LanguageE", lang_eq_cl), ("_ZN2nn8settingseqERKNS0_8LanguageERKNS0_12LanguageCodeE", lang_eq_lc),
    ("_ZN2nn8settingsneERKNS0_8LanguageERKNS0_12LanguageCodeE", lang_ne_lc), ("_ZN2nn8settingsneERKNS0_12LanguageCodeERKNS0_8LanguageE", lang_ne_cl),
    ("_ZN2nn7account12ListAllUsersEPiPNS0_3UidEi", list_users), ("_ZN2nn7account22TryOpenPreselectedUserEPNS0_10UserHandleE", open_user), ("_ZN2nn7account9GetUserIdEPNS0_3UidERKNS0_10UserHandleE", user_id),
    ("_ZN2nn7account11GetNicknameEPNS0_8NicknameERKNS0_3UidE", nickname), ("_ZN2nn7account16GetUserExistenceEPbRKNS0_3UidE", out_true), ("_ZN2nn7account32IsNetworkServiceAccountAvailableEPbRKNS0_10UserHandleE", out_false), ("_ZN2nn7account12AsyncContext7HasDoneEPb", out_true),
    ("_ZN2nn2vi10InitializeEv", zero), ("_ZN2nn2vi18OpenDefaultDisplayEPPNS0_7DisplayE", token), ("_ZN2nn2vi11CreateLayerEPPNS0_5LayerEPNS0_7DisplayE", token), ("_ZN2nn2vi15GetNativeWindowEPPvPNS0_5LayerE", token),
    ("_ZN2nn3hid15GetNpadStyleSetERKj", npad_style), ("_ZN2nn3hid21ShowControllerSupportEPNS0_27ControllerSupportResultInfoERKNS0_20ControllerSupportArgE", controller_support),
    ("_ZN2nn3hid12GetNpadStateEPNS0_16NpadFullKeyStateERKj", npad_state), ("_ZN2nn3hid12GetNpadStateEPNS0_16NpadJoyDualStateERKj", npad_state), ("_ZN2nn3hid12GetNpadStateEPNS0_16NpadJoyLeftStateERKj", npad_state),
    ("_ZN2nn3hid12GetNpadStateEPNS0_17NpadJoyRightStateERKj", npad_state), ("_ZN2nn3hid12GetNpadStateEPNS0_17NpadHandheldStateERKj", npad_state),
    ("_ZN2nn4time10InitializeEv", zero), ("_ZN2nn4time14ToCalendarTimeEPNS0_12CalendarTimeEPNS0_22CalendarAdditionalInfoERKNS0_9PosixTimeE", to_calendar), ("_ZN2nn4time13IsInitializedEv", one),
    ("_ZN2nn4time23StandardUserSystemClock14GetCurrentTimeEPNS0_9PosixTimeE", now), ("_ZN2nn4time26StandardNetworkSystemClock14GetCurrentTimeEPNS0_9PosixTimeE", now),
    ("_ZN2nn2oe10InitializeEv", zero), ("_ZN2nn2oe18GetDesiredLanguageEv", language), ("_ZN2nn2oe17GetDisplayVersionEPNS0_14DisplayVersionE", version),
    ("_ZN2nn2oe20GetCurrentFocusStateEv", one), ("_ZN2nn2oe16GetOperationModeEv", one), ("_ZN2nn2oe25TryPopNotificationMessageEPj", zero),
    ("_ZN2nn3aoc17CountAddOnContentEv", aoc_count), ("_ZN2nn3aoc16ListAddOnContentEPiii", aoc_list), ("_ZN2nn2fs17MountAddOnContentEPKciPvm", mount_aoc),
];
pub fn find(n: &str) -> Option<Hle> { let _ = kernel::uptime; TABLE.iter().chain(crate::audio::TABLE).find(|t| t.0 == n).map(|t| t.1) }

#[cfg(test)]
mod tests {
    #[test] fn dates() {
        let s = super::utc(1_775_257_415); assert_eq!(super::calendar(&s), [0xea, 7, 4, 3, 23, 3, 35, 0]); assert_eq!((s[2], super::unix(&s)), (5, 1_775_257_415)); // Friday, 2026-04-03 23:03:35 UTC
        assert_eq!(super::unix(&super::utc(0)), 0);
    }
    #[test] fn names() { assert_eq!(super::fit("Player"), "Player"); assert_eq!(super::fit(&"é".repeat(20)).len(), 32); assert_eq!(super::fit(&format!("a{}", "é".repeat(20))).len(), 31) }
    #[test] fn dlc_folder_names() {
        assert_eq!(super::aoc_index("0100EB500D92F001"), Some(1)); assert_eq!(super::aoc_index("0100eb500d92f035"), Some(0x35));
        for n in ["0100EB500D92E000", "0100EB500D92F000", "0100EB500D930000", "F001", "readme"] { assert_eq!(super::aoc_index(n), None, "{n}") }
    }
}
