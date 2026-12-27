//! The window of WWP Recomp: recompiles the first time, then holds the settings, edits the save and starts the game.
#![allow(non_snake_case)]
use crate::{config::Config, home, savegame::{self, Kind, Save}, setup, ui::{self, wide, Align::*, Style, Ui, R}};
use std::{os::windows::process::CommandExt, path::{Path, PathBuf}, process::{Command, Stdio}, sync::{Arc, Mutex}};
type W = usize;
#[repr(C)] struct WndClass { style: u32, proc_: unsafe extern "system" fn(W, u32, usize, isize) -> isize, a: i32, b: i32, inst: W, icon: W, cursor: W, brush: W, menu: *const u16, name: *const u16 }
#[link(name = "user32")] extern "system" { fn RegisterClassW(c: *const WndClass) -> u16; fn CreateWindowExW(e: u32, c: *const u16, t: *const u16, s: u32, x: i32, y: i32, w: i32, h: i32, p: W, m: W, i: W, l: W) -> W; fn DefWindowProcW(h: W, m: u32, w: usize, l: isize) -> isize; fn GetMessageW(m: *mut [u64; 6], h: W, a: u32, b: u32) -> i32; fn TranslateMessage(m: *const [u64; 6]) -> i32; fn DispatchMessageW(m: *const [u64; 6]) -> isize; fn PostQuitMessage(c: i32); fn AdjustWindowRect(r: *mut [i32; 4], s: u32, m: i32) -> i32; fn LoadCursorW(i: W, n: usize) -> W; fn LoadIconW(i: W, n: usize) -> W;
    fn GetDC(h: W) -> W; fn ReleaseDC(h: W, d: W) -> i32; fn ValidateRect(h: W, r: usize) -> i32; fn ShowWindow(h: W, c: i32) -> i32; fn SetForegroundWindow(h: W) -> i32; fn PostMessageW(h: W, m: u32, w: usize, l: isize) -> i32; fn SetTimer(h: W, i: usize, ms: u32, f: usize) -> usize; fn SetCapture(h: W) -> W; fn ReleaseCapture() -> i32; fn FindWindowW(c: *const u16, t: *const u16) -> W; fn MapVirtualKeyW(k: u32, t: u32) -> u32; fn GetKeyNameTextW(l: i32, s: *mut u16, n: i32) -> i32; fn GetSystemMetrics(i: i32) -> i32; }
#[link(name = "kernel32")] extern "system" { fn GetModuleHandleW(n: *const u16) -> W; fn GetLocalTime(t: *mut [u16; 8]); }
#[link(name = "gdi32")] extern "system" { fn GetDeviceCaps(d: W, i: i32) -> i32; }

const SIZE: (f32, f32) = (1040.0, 680.0); const CLASS: &str = "wwprecomp";
const PAGES: [&str; 6] = ["Play", "Video", "Sound & game", "Controls", "Save", "System"];
/// Our messages: something changed in the background; do `App::todo`; the game ended with code `w`.
const REFRESH: u32 = 0x8000; const DO: u32 = 0x8001; const ENDED: u32 = 0x8002;
#[derive(Clone, PartialEq)] enum Act { Play, PickGame, Recompile, Coins(u32), Unlock(Vec<Kind>), Restore(String), Open(PathBuf), TestPad, DropCache }
enum Modal { None, Say(String, String), Ask(String, String, &'static str, Act), Key(u32) }
#[derive(Default)] struct Work { busy: bool, at: f32, what: String, end: Option<Result<(), String>> }
struct App { ui: Ui, hwnd: W, page: usize, cfg: Config, check: setup::Check, ready: bool, art: Option<Vec<u32>>, save: Result<Save, String>, coins: String, backups: Vec<String>, pick: usize, modal: Modal, work: Arc<Mutex<Work>>, todo: Option<Act>, /** Recompiling by itself, after an update: no message at the end. */ quiet: bool, /** Where the first row of the page starts. */ top: f32 }

fn save_dir() -> PathBuf { std::env::var_os("GC_SAVE").map(PathBuf::from).unwrap_or_else(|| home().join("save")) }
fn backup_dir() -> PathBuf { std::env::var_os("GC_SAVE").map(|s| PathBuf::from(s).with_extension("backups")).unwrap_or_else(|| home().join("save-backups")) }
fn log_file() -> PathBuf { home().join("game.log") }
fn game_open() -> bool { unsafe { FindWindowW(wide("gcrecomp").as_ptr(), std::ptr::null()) != 0 } }
fn stamp() -> String { let mut t = [0; 8]; unsafe { GetLocalTime(&mut t) }; format!("{:04}-{:02}-{:02} {:02}.{:02}.{:02}", t[0], t[1], t[3], t[4], t[5], t[6]) }
fn dots(n: u32) -> String { let s = n.to_string(); s.char_indices().map(|(i, c)| if i > 0 && (s.len() - i) % 3 == 0 { format!(",{c}") } else { c.to_string() }).collect() }
fn plural(n: usize, one: &str, many: &str) -> String { format!("{n} {}", if n == 1 { one } else { many }) }
fn key_name(k: i32) -> String { unsafe { let s = MapVirtualKeyW(k as u32, 0); let ext = matches!(k, 0x21..=0x28 | 0x2D | 0x2E | 0x6F) as u32; let mut b = [0u16; 40]; let n = GetKeyNameTextW((s << 16 | ext << 24) as i32, b.as_mut_ptr(), 40); if n > 0 { String::from_utf16_lossy(&b[..n as usize]) } else { format!("Key {k:02X}") } } }
/// Cache made by the runtime (decoded sounds and ready shaders), in MB.
fn cache_mb() -> u64 { std::fs::read_dir(home().join("cache")).map_or(0, |r| r.flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum::<u64>() >> 20) }

impl App {
    unsafe fn new(k: f32) -> App {
        let cfg = Config::load(); let mut a = App { ui: Ui::new(SIZE.0, SIZE.1, k), hwnd: 0, page: 0, check: setup::check(&cfg.game()), ready: setup::ready(&home().join("gen")), cfg, art: None, save: Err(String::new()), coins: String::new(), backups: vec![], pick: 0, modal: Modal::None, work: Arc::default(), todo: None, quiet: false, top: 88.0 }; a.load_art(); a.load_save(); a
    }
    /// The cover comes from the user's dump.
    unsafe fn load_art(&mut self) { let r = R(276.0, 132.0, 256.0, 256.0); self.ui.rect(r, 0.0, ui::CARD); let d = self.cfg.game().join("control"); let p = ["icon_AmericanEnglish.dat", "icon_Japanese.dat"].map(|n| d.join(n)).into_iter().find(|p| p.is_file()); self.art = p.and_then(|p| self.ui.picture(r, &p)).map(|_| self.ui.grab(r)) }
    fn load_save(&mut self) { self.save = Save::open(&save_dir(), &self.cfg.game()); if let Ok(s) = &self.save { self.coins = s.coins().to_string() } self.backups = savegame::backups(&backup_dir()); self.pick = 0 }
    fn say(&mut self, t: &str, s: impl Into<String>) { self.modal = Modal::Say(t.into(), s.into()) }
    fn ask(&mut self, t: &str, s: impl Into<String>, yes: &'static str, a: Act) { self.modal = Modal::Ask(t.into(), s.into(), yes, a) }
    fn set(&mut self, k: &str, v: impl Into<String>) { self.cfg.set(k, v); if let Err(e) = self.cfg.save() { self.say("Settings", e) } }

    // ---- drawing; each pass also handles what was clicked
    fn draw(&mut self) {
        self.ui.off = !matches!(self.modal, Modal::None); self.ui.rect(R(0.0, 0.0, SIZE.0, SIZE.1), 0.0, ui::BACK); self.ui.rect(R(0.0, 0.0, 232.0, SIZE.1), 0.0, ui::SIDE);
        self.ui.text(R(28.0, 26.0, 190.0, 34.0), "WWP", 27.0, true, ui::TEXT, Left); let w = self.ui.width("WWP ", 27.0, true); self.ui.text(R(28.0 + w, 26.0, 190.0, 34.0), "Recomp", 27.0, false, ui::PINK, Left); self.ui.grad(R(28.0, 66.0, 60.0, 3.0), 1.5, ui::BLUE, ui::PINK);
        for (i, p) in PAGES.iter().enumerate() { if self.ui.button(R(16.0, 96.0 + 48.0 * i as f32, 200.0, 42.0), p, Style::Side(self.page == i)) && self.page != i { self.page = i; self.ui.leave(); if i == 4 { self.load_save() } } }
        if self.page != 0 && self.ready && self.ui.button(R(16.0, SIZE.1 - 74.0, 200.0, 52.0), "PLAY", Style::Main) { self.todo = Some(Act::Play) }
        if self.page != 0 { self.ui.text(R(276.0, 28.0, 600.0, 40.0), PAGES[self.page], 26.0, true, ui::TEXT, Left) }
        self.top = if self.page == 3 { 116.0 } else { 88.0 }; match self.page { 0 => self.home(), 1 => self.video(), 2 => self.sound(), 3 => self.controls(), 4 => self.saves(), _ => self.system() } self.dialog();
    }
    /// One setting: name and explanation on the left; returns the place for its control.
    fn row(&mut self, i: usize, name: &str, about: &str) -> R {
        let y = self.top + 76.0 * i as f32; self.ui.frame(R(276.0, y, 736.0, 66.0), 10.0, ui::CARD, ui::EDGE); self.ui.text(R(296.0, y + 10.0, 440.0, 24.0), name, 15.5, true, ui::TEXT, Left); self.ui.text(R(296.0, y + 34.0, 440.0, 20.0), about, 12.5, false, ui::DIM, Left); R(752.0, y + 15.0, 240.0, 36.0)
    }
    fn switch(&mut self, i: usize, k: &str, name: &str, about: &str) { let r = self.row(i, name, about); let on = self.cfg.on(k); if self.ui.toggle(r, on) { self.set(k, if on { "0" } else { "1" }) } }
    fn pick(&mut self, i: usize, k: &str, name: &str, about: &str, v: &[(&str, &str)]) { let r = self.row(i, name, about); let at = v.iter().position(|x| x.0 == self.cfg.get(k)).unwrap_or(0); let n: Vec<&str> = v.iter().map(|x| x.1).collect(); if let Some(j) = self.ui.choice(r, &n, at) { self.set(k, v[j].0) } }
    fn home(&mut self) {
        if !self.ready { return self.install() }
        self.ui.frame(R(256.0, 112.0, 756.0, 296.0), 14.0, ui::CARD, ui::EDGE); let art = R(276.0, 132.0, 256.0, 256.0); if let Some(a) = &self.art { self.ui.stamp(art, a) } else { self.ui.grad(art, 12.0, ui::BLUE, ui::PINK) }
        self.ui.text(R(256.0, 40.0, 700.0, 44.0), "Ready to play", 30.0, true, ui::TEXT, Left);
        self.ui.text(R(560.0, 140.0, 440.0, 34.0), "GROOVE COASTER", 25.0, true, ui::TEXT, Left); self.ui.text(R(560.0, 172.0, 440.0, 30.0), "WAI WAI PARTY!!!!", 21.0, true, ui::PINK, Left);
        let dlc = if self.cfg.on("dlc") { plural(self.check.dlc, "DLC installed", "DLCs installed") } else { "DLCs turned off".into() }; self.ui.text(R(560.0, 208.0, 440.0, 22.0), &format!("Version 1.0.22   \u{2022}   {dlc}"), 14.0, false, ui::DIM, Left);
        let res = RES.iter().find(|r| r.0 == self.cfg.get("resolution")).map_or("", |r| r.1); let win = if self.cfg.get("window") == "full" { "Full screen".into() } else { format!("Window {}", self.cfg.get("window").replace('x', " x ")) };
        self.ui.text(R(560.0, 232.0, 440.0, 22.0), &format!("Image {res}   \u{2022}   {win}"), 14.0, false, ui::DIM, Left);
        let open = game_open(); if !self.check.ok { self.ui.text(R(560.0, 262.0, 440.0, 22.0), "The game folder was not found. Choose it in System.", 14.0, true, ui::RED, Left) } else if open { self.ui.text(R(560.0, 262.0, 440.0, 22.0), "The game is already open.", 14.0, true, ui::YELLOW, Left) }
        if self.ui.button(R(560.0, 306.0, 300.0, 72.0), "PLAY", Style::Main) { self.todo = Some(Act::Play) }
        let tips = [("Keyboard", "Enter confirms, Esc goes back, arrows move. Change them in Controls."), ("Full screen", "F11 or Alt+Enter, at any time."), ("Getting started", "On the title screen, press L + R (Q + E on the keyboard).")];
        for (i, (a, b)) in tips.iter().enumerate() { let x = 256.0 + 256.0 * i as f32; self.ui.frame(R(x, 432.0, 244.0, 112.0), 12.0, ui::CARD, ui::EDGE); self.ui.text(R(x + 18.0, 446.0, 210.0, 24.0), a, 15.0, true, ui::TEXT, Left); self.ui.para(R(x + 18.0, 474.0, 210.0, 64.0), b, 13.5, ui::DIM); }
        self.ui.text(R(256.0, 640.0, 756.0, 20.0), "For personal use with your own copy of the game. Do not share the gen and cache folders.", 12.0, false, ui::DIM, Left);
    }
    fn install(&mut self) {
        self.ui.text(R(256.0, 40.0, 700.0, 44.0), "Recompile the game", 30.0, true, ui::TEXT, Left); self.ui.para(R(256.0, 88.0, 740.0, 60.0), "The first time, WWP Recomp translates the code of your own Switch copy to Windows. It takes a few seconds and nothing leaves your computer.", 14.5, ui::DIM);
        self.ui.frame(R(256.0, 152.0, 756.0, 230.0), 14.0, ui::CARD, ui::EDGE); self.ui.text(R(280.0, 168.0, 400.0, 26.0), "Game folder", 16.0, true, ui::TEXT, Left); let p = self.cfg.game(); let p = p.canonicalize().map(|c| c.to_string_lossy().trim_start_matches(r"\\?\").to_string()).unwrap_or_else(|_| p.display().to_string());
        self.ui.text(R(280.0, 196.0, 540.0, 24.0), &p, 13.5, false, ui::DIM, Left); let busy = self.work.lock().unwrap().busy; if self.ui.button(R(840.0, 174.0, 148.0, 40.0), "Choose...", Style::Plain) && !busy { self.todo = Some(Act::PickGame) }
        let mut v: Vec<(String, bool)> = self.check.items.iter().map(|i| (i.0.to_string(), i.1)).collect(); v.push((if self.check.dlc > 0 { plural(self.check.dlc, "DLC found", "DLCs found") } else { "No DLCs (optional)".into() }, true));
        for (i, (n, ok)) in v.iter().enumerate() { let y = 238.0 + 33.0 * i as f32; self.ui.rect(R(282.0, y + 5.0, 14.0, 14.0), 7.0, if *ok { ui::GREEN } else { ui::RED }); self.ui.text(R(308.0, y, 640.0, 24.0), &if *ok { n.clone() } else { format!("{n}: not found") }, 14.5, false, ui::TEXT, Left) }
        let (at, what) = { let w = self.work.lock().unwrap(); (w.at, w.what.clone()) };
        if busy { self.ui.text(R(256.0, 412.0, 640.0, 26.0), &what, 15.0, true, ui::TEXT, Left); self.ui.text(R(912.0, 412.0, 100.0, 26.0), &format!("{}%", (at * 100.0) as u32), 15.0, true, ui::TEXT, Right); self.ui.meter(R(256.0, 446.0, 756.0, 14.0), at) }
        else if self.check.ok { if self.ui.button(R(256.0, 410.0, 300.0, 72.0), "RECOMPILE", Style::Main) { self.todo = Some(Act::Recompile) } }
        else { self.ui.para(R(256.0, 410.0, 740.0, 60.0), "Choose the folder extracted from your copy, the one that contains exefs and romfs (and dlc, if you have any).", 14.5, ui::YELLOW); }
    }
    fn video(&mut self) {
        self.pick(0, "resolution", "Image resolution", "The original is 720p. Higher is sharper and needs a faster GPU.", &RES);
        self.pick(1, "window", "Window", "F11 or Alt+Enter toggles full screen during the game.", &[("1280x720", "1280 x 720"), ("1600x900", "1600 x 900"), ("1920x1080", "1920 x 1080"), ("2560x1440", "2560 x 1440"), ("960x540", "960 x 540"), ("full", "Full screen")]);
        self.pick(2, "fps", "FPS meter", "Frames per second, drawn over the image.", &[("0", "Off"), ("1", "FPS only"), ("2", "FPS and times")]);
        self.pick(3, "fps_corner", "Meter position", "The corner of the screen where it appears.", &[("0", "Top left"), ("1", "Top right"), ("2", "Bottom left"), ("3", "Bottom right")]);
        self.switch(4, "vsync", "Vertical sync", "Prevents tearing, but may add a little input delay.");
        self.ui.text(R(276.0, 478.0, 736.0, 22.0), "The game always runs at 60 frames per second: the notes depend on it.", 13.0, false, ui::DIM, Left);
    }
    fn sound(&mut self) {
        let r = self.row(0, "Volume", "Overall volume of the game."); let v = self.cfg.get("volume").parse().unwrap_or(100); if let Some(n) = self.ui.slider(1, r, v) { self.set("volume", n.to_string()) }
        self.switch(1, "mute_background", "Mute in the background", "No sound while another window is in front.");
        let r = self.row(2, "Player name", "Shown in the menu and during songs."); let n = self.cfg.get("name").to_string(); if let Some(n) = self.ui.field(2, r, &n, 16, false) { if !n.trim().is_empty() { self.set("name", crate::hle::fit(n.trim())) } }
        // The game keeps its language in the save (first byte: 0 Japanese, 1 English) and only asks the console when there is no save.
        let r = self.row(3, "Game language", "Same as in the game's options: English or Japanese."); let f = save_dir().join("SaveConfig"); let data = std::fs::read(&f).ok().filter(|d| d.len() == 64); let en = data.as_ref().map_or(self.cfg.get("language") != "ja", |d| d[0] != 0);
        if self.ui.choice(r, &["English", "Japanese"], !en as usize).is_some() { if game_open() { self.say("Language", "Close the game before changing the language.") } else { self.set("language", if en { "ja" } else { "en-US" }); if let Some(mut d) = data { d[0] = !en as u8; if let Err(e) = std::fs::write(&f, d) { self.say("Language", e.to_string()) } } } }
        self.switch(4, "dlc", "DLCs", "Uses the DLCs in the game folder.");
    }
    fn controls(&mut self) {
        const N: [(&str, u32); 24] = [("A", 0), ("B", 1), ("X", 2), ("Y", 3), ("L", 6), ("R", 7), ("ZL", 8), ("ZR", 9), ("Up", 13), ("Down", 15), ("Left", 12), ("Right", 14), ("+", 10), ("\u{2212}", 11), ("Left stick press", 4), ("Right stick press", 5), ("Left stick \u{2191}", 17), ("Left stick \u{2193}", 19), ("Left stick \u{2190}", 16), ("Left stick \u{2192}", 18), ("Right stick \u{2191}", 21), ("Right stick \u{2193}", 23), ("Right stick \u{2190}", 20), ("Right stick \u{2192}", 22)];
        self.ui.text(R(276.0, 72.0, 500.0, 22.0), "Keyboard: click a key to change it.", 13.5, false, ui::DIM, Left); if self.ui.button(R(852.0, 40.0, 160.0, 36.0), "Reset keys", Style::Plain) { self.set("keys", "") }
        let keys = self.cfg.keys(); for (i, (n, b)) in N.iter().enumerate() { let (x, y) = (276.0 + 248.0 * (i / 8) as f32, 102.0 + 48.0 * (i % 8) as f32); self.ui.frame(R(x, y, 240.0, 42.0), 8.0, ui::CARD, ui::EDGE); self.ui.text(R(x + 12.0, y, 126.0, 42.0), n, if *b < 4 { 15.0 } else { 12.5 }, true, ui::TEXT, Left);
            let k: Vec<String> = keys.iter().filter(|k| k.1 == *b).map(|k| key_name(k.0)).collect(); let k = if k.is_empty() { "\u{2013}".into() } else { k.join(" / ") }; if self.ui.button(R(x + 136.0, y + 6.0, 98.0, 30.0), &k, Style::Plain) { self.modal = Modal::Key(*b) } }
        self.pick(5, "gamepad", "Gamepad buttons", "By position: the right one is A. By letter: as printed on Xbox pads.", &[("position", "By position"), ("letter", "By letter")]);
        let r = self.row(6, "Test controllers", "Shows what the gamepad and the Joy-Cons send."); if self.ui.button(r, "Open test", Style::Plain) { self.todo = Some(Act::TestPad) }
    }
    fn saves(&mut self) {
        let e = match &self.save { Ok(_) => None, Err(e) => Some(e.clone()) }; if let Some(e) = e { self.ui.para(R(276.0, 96.0, 720.0, 60.0), &e, 15.0, ui::DIM); return self.restore_row(170.0) }
        let (coins, counts): (u32, Vec<_>) = { let s = self.save.as_ref().unwrap(); (s.coins(), savegame::KINDS.iter().map(|k| (k.0, k.1, s.count(k.0))).collect()) };
        self.ui.text(R(276.0, 68.0, 520.0, 20.0), "Every change makes a backup of the save first.", 13.0, false, ui::DIM, Left);
        self.ui.frame(R(276.0, 98.0, 736.0, 62.0), 10.0, ui::CARD, ui::EDGE); self.ui.text(R(296.0, 98.0, 330.0, 62.0), &format!("G Coins: {}", dots(coins)), 17.0, true, ui::YELLOW, Left);
        if let Some(t) = self.ui.field(3, R(650.0, 110.0, 180.0, 38.0), &self.coins.clone(), 9, true) { self.coins = t } let now = self.ui.typing(3).unwrap_or(&self.coins).to_string();
        if self.ui.button(R(842.0, 110.0, 150.0, 38.0), "Change coins", Style::Plain) { match now.parse::<u32>() { Ok(n) if n != coins => self.ask("Change G Coins", format!("Change from {} to {}?", dots(coins), dots(n)), "Change", Act::Coins(n)), Ok(_) => self.say("Change G Coins", "Type a value different from the current one in the box."), Err(_) => self.say("Change G Coins", "Type a value from 0 to 999,999,999.") } }
        for (i, (k, n, (have, all))) in counts.iter().enumerate() {
            let y = 172.0 + 50.0 * i as f32; self.ui.frame(R(276.0, y, 736.0, 44.0), 9.0, ui::CARD, ui::EDGE); self.ui.text(R(296.0, y, 150.0, 44.0), n, 15.0, true, ui::TEXT, Left); self.ui.meter(R(450.0, y + 18.0, 250.0, 8.0), *have as f32 / (*all).max(1) as f32);
            self.ui.text(R(712.0, y, 110.0, 44.0), &format!("{have} of {all}"), 13.5, false, ui::DIM, Right);
            if have >= all { self.ui.text(R(842.0, y, 150.0, 44.0), "All unlocked", 14.0, true, ui::GREEN, Center) } else if self.ui.button(R(842.0, y + 6.0, 150.0, 32.0), "Unlock all", Style::Plain) { let m = all - have; self.ask(&format!("Unlock {n}"), format!("{} in your save.", plural(m, "item will be unlocked", "items will be unlocked")), "Unlock", Act::Unlock(vec![*k])) } }
        let miss: usize = counts.iter().map(|c| c.2 .1 - c.2 .0).sum(); if miss > 0 && self.ui.button(R(812.0, 40.0, 200.0, 42.0), "UNLOCK ALL", Style::Main) { self.ask("Unlock all", format!("{}: songs, navigators, skins, sound effects, avatars, titles and messages.\nMissions and high scores do not change.", plural(miss, "item will be unlocked", "items will be unlocked")), "Unlock all", Act::Unlock(savegame::KINDS.iter().map(|k| k.0).collect())) }
        self.restore_row(534.0); self.ui.para(R(276.0, 612.0, 736.0, 44.0), "The songs and items are those of the game and of the DLCs you have installed. Installed a new DLC? Open the game once before unlocking its songs.", 12.5, ui::DIM);
    }
    fn restore_row(&mut self, y: f32) {
        self.ui.frame(R(276.0, y, 736.0, 62.0), 10.0, ui::CARD, ui::EDGE); self.ui.text(R(296.0, y, 170.0, 62.0), "Save backups", 15.0, true, ui::TEXT, Left);
        if self.backups.is_empty() { return self.ui.text(R(470.0, y, 520.0, 62.0), "None yet", 14.0, false, ui::DIM, Right) }
        let b: Vec<&str> = self.backups.iter().map(String::as_str).collect(); if let Some(i) = self.ui.choice(R(470.0, y + 13.0, 360.0, 36.0), &b, self.pick) { self.pick = i }
        if self.ui.button(R(842.0, y + 13.0, 150.0, 36.0), "Restore", Style::Plain) { let n = self.backups[self.pick].clone(); self.ask("Restore backup", format!("The save will go back to:\n{n}\nAnything played after that leaves the save. The current one is backed up too."), "Restore", Act::Restore(n)) }
    }
    fn system(&mut self) {
        let g = self.cfg.game(); let r = self.row(0, "Game folder", &if self.check.ok { format!("Found, with {}.", plural(self.check.dlc, "DLC", "DLCs")) } else { format!("Not found: {}", g.display()) }); if self.ui.button(r, "Choose...", Style::Plain) { self.todo = Some(Act::PickGame) }
        let busy = { let w = self.work.lock().unwrap(); w.busy.then(|| (w.at, w.what.clone())) }; let r = self.row(1, "Recompilation", busy.as_ref().map_or("Translates your copy again. Does not touch the save.", |b| b.1.as_str())); if let Some((at, _)) = busy { self.ui.meter(R(r.0, r.1 + 12.0, r.2, 12.0), at) } else if self.ui.button(r, "Recompile again", Style::Plain) { self.todo = Some(Act::Recompile) }
        self.switch(2, "return", "Return here after the game", "When off, WWP Recomp closes together with the game.");
        let r = self.row(3, "Clear cache", "Deletes the decoded sounds; the game makes them again as needed."); if self.ui.button(r, "Clear...", Style::Danger) { let m = cache_mb(); self.ask("Clear cache", format!("Delete {m} MB of cache? The next start of the game will be slower. The save does not change."), "Clear", Act::DropCache) }
        let r = self.row(4, "Files", "The log of the last session helps to understand a problem."); if self.ui.button(R(r.0, r.1, 114.0, 36.0), "Open folder", Style::Plain) { self.todo = Some(Act::Open(home())) } if self.ui.button(R(r.0 + 126.0, r.1, 114.0, 36.0), "View log", Style::Plain) { if log_file().is_file() { self.todo = Some(Act::Open(log_file())) } else { self.say("Log", "There is no log yet: it is created when you start the game from here.") } }
    }
    fn dialog(&mut self) {
        if matches!(self.modal, Modal::None) { return } if !self.ui.off { self.ui.io.click = false; self.ui.io.text.clear() } self.ui.off = false;
        self.ui.rect(R(0.0, 0.0, SIZE.0, SIZE.1), 0.0, 0xb0060812); let b = R(290.0, 210.0, 460.0, 260.0); self.ui.frame(b, 14.0, 0xff1c2240, 0xff3a4370); let (ok, no) = (R(b.0 + b.2 - 194.0, b.1 + b.3 - 66.0, 170.0, 44.0), R(b.0 + b.2 - 330.0, b.1 + b.3 - 66.0, 124.0, 44.0));
        let keys = std::mem::take(&mut self.ui.io.text); let (enter, esc) = (keys.contains('\r'), keys.contains('\u{1b}'));
        let (t, s) = match &self.modal { Modal::Say(t, s) | Modal::Ask(t, s, ..) => (t.clone(), s.clone()), _ => ("Press a key".into(), "The next key you press will be used for this button. Click Cancel to give up.".into()) };
        self.ui.text(R(b.0 + 24.0, b.1 + 18.0, 412.0, 32.0), &t, 19.0, true, ui::TEXT, Left); self.ui.para(R(b.0 + 24.0, b.1 + 60.0, 412.0, 130.0), &s, 14.5, ui::DIM);
        match std::mem::replace(&mut self.modal, Modal::None) {
            Modal::Say(t, s) => if !(self.ui.button(ok, "OK", Style::Main) || enter || esc) { self.modal = Modal::Say(t, s) },
            Modal::Ask(t, s, yes, a) => { let y = self.ui.button(ok, yes, Style::Main) || enter; let n = self.ui.button(no, "Cancel", Style::Plain) || esc; if y { self.todo = Some(a) } else if !n { self.modal = Modal::Ask(t, s, yes, a) } }
            Modal::Key(k) => if let Some(v) = self.ui.io.key.take() { if v == 0x7A { self.say("Reserved key", "F11 toggles full screen. Choose another key.") } else { self.cfg.bind(v, k); if let Err(e) = self.cfg.save() { self.say("Controls", e) } } } else if !self.ui.button(ok, "Cancel", Style::Plain) { self.modal = Modal::Key(k) },
            Modal::None => {} }
    }

    // ---- actions
    fn play(&mut self) {
        if game_open() { return self.say("Play", "The game is already open.") } self.check = setup::check(&self.cfg.game()); if !self.check.ok { return self.say("Play", "The game folder was not found. Choose it in System, Game folder.") }
        if self.work.lock().unwrap().busy { return self.say("Play", "Wait for the recompilation to finish.") } if !setup::ready(&home().join("gen")) { self.ready = false; self.page = 0; return }
        let run = || -> std::io::Result<std::process::Child> { let log = std::fs::File::create(log_file())?; Command::new(std::env::current_exe()?).arg(self.cfg.game()).envs(self.cfg.env()).stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log).spawn() };
        match run() { Err(e) => self.say("Play", format!("The game did not open: {e}")), Ok(mut c) => { let h = self.hwnd; unsafe { ShowWindow(h, 0) }; std::thread::spawn(move || { let code = c.wait().ok().and_then(|s| s.code()).unwrap_or(-1); unsafe { PostMessageW(h, ENDED, code as u32 as usize, 0) } }); } }
    }
    fn recompile(&mut self) {
        { let mut w = self.work.lock().unwrap(); if w.busy { return } *w = Work { busy: true, ..Default::default() } } if game_open() { self.work.lock().unwrap().busy = false; return self.say("Recompile", "Close the game first.") }
        let (w, d, h) = (self.work.clone(), self.cfg.game(), self.hwnd);
        std::thread::spawn(move || { let r = setup::recompile(&d, &home().join("gen"), &mut |p, s| { let mut w = w.lock().unwrap(); w.at = p; w.what = s.into(); drop(w); unsafe { PostMessageW(h, REFRESH, 0, 0) }; }); let mut g = w.lock().unwrap(); g.busy = false; g.end = Some(r); drop(g); unsafe { PostMessageW(h, REFRESH, 0, 0) }; });
    }
    /// Backup, change, write. The files are read again first: the game may have written them since.
    fn edit(&mut self, f: impl FnOnce(&mut Save) -> String) {
        if game_open() { return self.say("Save", "Close the game before changing the save: it would overwrite the change.") }
        let r = Save::open(&save_dir(), &self.cfg.game()).and_then(|mut s| { savegame::backup(&save_dir(), &backup_dir(), &stamp())?; let m = f(&mut s); s.write()?; Ok(m) }); self.load_save();
        match r { Ok(m) => self.say("Done", m), Err(e) => self.say("Save", e) }
    }
    fn act(&mut self, a: Act) { match a {
        Act::Play => self.play(), Act::Recompile => self.recompile(), Act::PickGame => {}
        Act::Coins(n) => self.edit(|s| { s.set_coins(n); format!("You now have {} G Coins.", dots(s.coins())) }),
        Act::Unlock(v) => { let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()); self.edit(|s| { let n: usize = v.iter().map(|k| s.unlock(*k, now)).sum(); format!("{} in the save.", plural(n, "item unlocked", "items unlocked")) }) }
        Act::Restore(n) => { if game_open() { return self.say("Save", "Close the game before restoring.") } let r = if save_dir().join("SaveProperty").is_file() { savegame::backup(&save_dir(), &backup_dir(), &stamp()).map(|_| ()) } else { Ok(()) }.and_then(|_| savegame::restore(&backup_dir().join(&n), &save_dir())); self.load_save(); match r { Ok(()) => self.say("Done", format!("The save is back to {n}.")), Err(e) => self.say("Save", e) } }
        Act::Open(p) => { let r = if p.is_dir() { Command::new("explorer").arg(p).spawn() } else { Command::new("notepad").arg(p).spawn() }; if let Err(e) = r { self.say("Files", e.to_string()) } }
        Act::TestPad => { let r = std::env::current_exe().and_then(|e| Command::new(e).arg("--controllers").creation_flags(0x10).spawn()); if let Err(e) = r { self.say("Controls", e.to_string()) } }
        Act::DropCache => { if game_open() { return self.say("Cache", "Close the game first.") } let mut bad = 0; if let Ok(r) = std::fs::read_dir(home().join("cache")) { for e in r.flatten() { let p = e.path(); if matches!(p.extension().and_then(|x| x.to_str()), Some("pcm" | "tmp")) || p.ends_with("shaders.bin") { bad += std::fs::remove_file(p).is_err() as u32 } } } if bad == 0 { self.say("Done", "The cache was cleared.") } else { self.say("Cache", format!("{bad} files could not be deleted.")) } }
    } }
    fn game_folder(&mut self, p: &Path) {
        // The folder itself, or the only one inside it that looks like the game.
        let inner = std::fs::read_dir(p).ok().and_then(|r| r.flatten().map(|e| e.path()).find(|d| d.join("exefs").is_dir())); let p = if p.join("exefs").is_dir() { p.to_path_buf() } else { inner.unwrap_or(p.to_path_buf()) };
        let c = setup::check(&p); if !c.ok { let m: Vec<_> = c.items.iter().filter(|i| !i.1).map(|i| i.0).collect(); return self.say("Game folder", format!("This folder cannot be used. Missing:\n{}", m.join("\n"))) } self.set("game", p.to_string_lossy()); self.check = c; unsafe { self.load_art() } self.load_save();
    }
}
const RES: [(&str, &str); 4] = [("1", "720p (original)"), ("1.5", "1080p"), ("2", "1440p"), ("3", "4K")];

static mut APP: Option<App> = None;
/// The window has one thread; this is only borrowed between messages (`DO` and the folder dialog run with nothing borrowed).
unsafe fn app() -> Option<&'static mut App> { (*std::ptr::addr_of_mut!(APP)).as_mut() }
unsafe fn redraw(h: W) {
    let Some(a) = app() else { return }; if let Some(r) = { let mut w = a.work.lock().unwrap(); w.end.take() } { a.ready = setup::ready(&home().join("gen")); match r { Ok(()) => if !std::mem::take(&mut a.quiet) { a.say("Done", "The game was recompiled on this computer.") }, Err(e) => a.say("Recompile", e) } }
    a.draw(); let fresh = a.ui.io.click || !a.ui.io.text.is_empty() || a.ui.io.key.is_some(); a.ui.io.click = false; a.ui.io.text.clear(); a.ui.io.key = None; if fresh { a.draw() } if a.todo.is_some() { PostMessageW(h, DO, 0, 0); }
    let d = GetDC(h); a.ui.show(d); ReleaseDC(h, d);
}
unsafe extern "system" fn wndproc(h: W, m: u32, w: usize, l: isize) -> isize {
    let at = |a: &mut App| a.ui.io.mouse = ((l as u16 as i16) as f32 / a.ui.k, ((l >> 16) as u16 as i16) as f32 / a.ui.k);
    match m {
        0x0F => { ValidateRect(h, 0); redraw(h) } 0x14 => return 1,
        0x200 => { if let Some(a) = app() { at(a) } redraw(h) } 0x201 | 0x203 => { SetCapture(h); if let Some(a) = app() { at(a); a.ui.io.click = true; a.ui.io.held = true } redraw(h) } 0x202 => { ReleaseCapture(); if let Some(a) = app() { at(a); a.ui.io.held = false } redraw(h) }
        0x102 => { if let Some(a) = app() { if let Some(c) = char::from_u32(w as u32) { a.ui.io.text.push(c) } } redraw(h) }
        0x100 | 0x104 if app().is_some_and(|a| matches!(a.modal, Modal::Key(_))) => { if let Some(a) = app() { a.ui.io.key = Some(w as i32) } redraw(h); let mut x = [0u64; 6]; eat(&mut x, h) }
        REFRESH => redraw(h), 0x113 => if app().is_some_and(|a| a.page == 0 && a.ready) { redraw(h) },
        DO => { let Some(t) = app().and_then(|a| a.todo.take()) else { return 0 }; if t == Act::PickGame { let p = ui::pick_folder(h, "Choose the folder with exefs and romfs"); if let (Some(p), Some(a)) = (p, app()) { a.game_folder(&p) } } else if let Some(a) = app() { a.act(t) } redraw(h) }
        ENDED => { let Some(a) = app() else { return 0 }; if w == 0 && !a.cfg.on("return") { PostQuitMessage(0); return 0 } a.load_save(); ShowWindow(h, 5); SetForegroundWindow(h);
            if w != 0 { let s = std::fs::read(log_file()).unwrap_or_default(); let s = String::from_utf8_lossy(&s); let last = s.lines().rev().find(|l| ["error:", "fault", "exception", "Abort", "unavailable"].iter().any(|k| l.contains(k))).unwrap_or("").trim().chars().take(160).collect::<String>(); a.say("The game closed with an error", format!("Code {}. {last}\nThe full log is in System, View log.", w as u32 as i32)) } redraw(h) }
        0x10 => { if app().is_some_and(|a| a.work.lock().unwrap().busy) { return 0 } PostQuitMessage(0) }
        _ => return DefWindowProcW(h, m, w, l) } 0
}
/// Drops the characters of a key that was just captured.
unsafe fn eat(x: &mut [u64; 6], h: W) { #[link(name = "user32")] extern "system" { fn PeekMessageW(m: *mut [u64; 6], h: W, a: u32, b: u32, r: u32) -> i32; } while PeekMessageW(x, h, 0x102, 0x102, 1) != 0 {} }

pub fn run() { unsafe {
    let cls = wide(CLASS); let old = FindWindowW(cls.as_ptr(), std::ptr::null()); if old != 0 && std::env::var_os("GC_SAVE").is_none() { ShowWindow(old, 5); SetForegroundWindow(old); return }
    let d = GetDC(0); let dpi = GetDeviceCaps(d, 88) as f32 / 96.0; ReleaseDC(0, d); let (sw, sh) = (GetSystemMetrics(0) as f32, GetSystemMetrics(1) as f32); let k = dpi.min(sw * 0.96 / SIZE.0).min(sh * 0.88 / SIZE.1);
    if let Some(p) = std::env::var_os("GC_PAGES") { return shots(Path::new(&p)) }
    let inst = GetModuleHandleW(std::ptr::null()); RegisterClassW(&WndClass { style: 3, proc_: wndproc, a: 0, b: 0, inst, icon: LoadIconW(inst, 1), cursor: LoadCursorW(0, 32512), brush: 0, menu: std::ptr::null(), name: cls.as_ptr() });
    let mut r = [0, 0, (SIZE.0 * k) as i32, (SIZE.1 * k) as i32]; let st = 0x00CA0000; AdjustWindowRect(&mut r, st, 0); let (w, h) = (r[2] - r[0], r[3] - r[1]);
    let mut a = App::new(k); if a.check.ok && setup::stale(&home().join("gen")) { a.todo = Some(Act::Recompile); a.quiet = true } let hwnd = CreateWindowExW(0, cls.as_ptr(), wide("WWP Recomp").as_ptr(), st, ((sw as i32 - w) / 2).max(0), ((sh as i32 - h) / 2).max(0), w, h, 0, 0, inst, 0); a.hwnd = hwnd; *std::ptr::addr_of_mut!(APP) = Some(a);
    ShowWindow(hwnd, 5); SetForegroundWindow(hwnd); SetTimer(hwnd, 1, 1000, 0); let mut m = [0u64; 6]; while GetMessageW(&mut m, 0, 0, 0) > 0 { TranslateMessage(&m); DispatchMessageW(&m); }
} }
/// GC_PAGES=folder: draws every page into PNG files, without a window (to check the layout).
unsafe fn shots(d: &Path) {
    let _ = std::fs::create_dir_all(d); let mut a = App::new(1.0); a.ui.io.mouse = (-1.0, -1.0);
    let put = |a: &mut App, n: &str| { a.draw(); let (w, h, p) = a.ui.pixels(); let v: Vec<u8> = (0..h).rev().flat_map(|y| p[y * w..][..w].iter().flat_map(|c| [(c >> 16) as u8, (c >> 8) as u8, *c as u8, 255])).collect(); crate::render::png(&d.join(format!("{n}.png")).to_string_lossy(), w, h, &v) };
    let ready = a.ready; a.ready = true; for i in 0..PAGES.len() { a.page = i; put(&mut a, &format!("{i}")) } a.page = 4; a.ask("Unlock all", "1,200 items will be unlocked.", "Unlock all", Act::Play); put(&mut a, "dialog"); a.modal = Modal::None;
    a.page = 0; a.ready = false; put(&mut a, "recompile"); *a.work.lock().unwrap() = Work { busy: true, at: 0.45, what: "Translating the video libraries...".into(), end: None }; put(&mut a, "progress"); a.ready = ready;
}
#[cfg(test)] mod tests { #[test] fn numbers() { assert_eq!([super::dots(0), super::dots(999), super::dots(100000), super::dots(1234567)], ["0", "999", "100,000", "1,234,567"]) } }
