//! Settings of the launcher: `settings.txt`, one `name = value` per line. The game receives them as GC_* variables.
use crate::{hle, home, input};
use std::{collections::BTreeMap, fs, path::PathBuf};
#[derive(Clone, PartialEq, Debug, Default)] pub struct Config(BTreeMap<String, String>);
const DEFAULTS: [(&str, &str); 14] = [("game", ""), ("resolution", "1"), ("window", "1280x720"), ("vsync", "0"), ("fps", "0"), ("fps_corner", "1"), ("volume", "100"), ("mute_background", "0"), ("name", hle::NAME), ("language", "en-US"), ("dlc", "1"), ("gamepad", "position"), ("keys", ""), ("return", "1")];
/// Setting -> variable the game reads.
const ENV: [(&str, &str); 12] = [("resolution", "GC_SCALE"), ("window", "GC_WINDOW"), ("vsync", "GC_VSYNC"), ("fps", "GC_FPS"), ("fps_corner", "GC_FPS_AT"), ("volume", "GC_VOLUME"), ("mute_background", "GC_MUTE"), ("name", "GC_NAME"), ("language", "GC_LANG"), ("dlc", "GC_DLC"), ("gamepad", "GC_PAD"), ("keys", "GC_MAP")];
impl Config {
    fn file() -> PathBuf { home().join("settings.txt") }
    pub fn load() -> Config { Config::parse(&fs::read_to_string(Config::file()).unwrap_or_default()) }
    pub fn save(&self) -> Result<(), String> { let p = Config::file(); let t = p.with_extension("tmp"); fs::write(&t, self.text()).and_then(|_| fs::rename(&t, &p)).map_err(|e| format!("Could not save the settings: {e}")) }
    fn parse(s: &str) -> Config { Config(s.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).filter(|(k, _)| DEFAULTS.iter().any(|d| d.0 == k)).collect()) }
    fn text(&self) -> String { DEFAULTS.iter().map(|(k, _)| format!("{k} = {}\r\n", self.get(k))).collect() }
    pub fn get(&self, k: &str) -> &str { self.0.get(k).map(String::as_str).unwrap_or_else(|| DEFAULTS.iter().find(|d| d.0 == k).unwrap_or_else(|| panic!("{k}")).1) }
    pub fn on(&self, k: &str) -> bool { self.get(k) == "1" }
    pub fn set(&mut self, k: &str, v: impl Into<String>) { self.0.insert(k.into(), v.into().replace(['\r', '\n'], " ")); }
    /// The dump: the chosen folder, or `game` beside the program.
    pub fn game(&self) -> PathBuf { match self.get("game") { "" => home().join("game"), p => PathBuf::from(p) } }
    pub fn env(&self) -> Vec<(&'static str, String)> { ENV.iter().map(|(k, e)| (*e, if *k == "name" && self.get(k).trim().is_empty() { hle::NAME.into() } else { self.get(k).to_string() })).collect() }
    pub fn keys(&self) -> Vec<(i32, u32)> { let m = input::parse_map(self.get("keys")); if m.is_empty() { input::default_map() } else { m } }
    /// Gives `key` to `button`, taking it from any other; a button keeps only its new key.
    pub fn bind(&mut self, key: i32, button: u32) { let mut m = self.keys(); m.retain(|(k, b)| *k != key && *b != button); m.push((key, button)); self.set("keys", m.iter().map(|(k, b)| format!("{k:02X}:{b}")).collect::<Vec<_>>().join(",")) }
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn round_trip() { let mut c = Config::parse("fps = 2\njunk = 1\nname =  Ana = B \n"); assert_eq!((c.get("fps"), c.get("name"), c.get("volume")), ("2", "Ana = B", "100")); c.set("name", "x\ny"); assert_eq!(Config::parse(&c.text()).get("name"), "x y");
        let e = c.env(); assert!(e.contains(&("GC_FPS", "2".into())) && !e.iter().any(|x| x.0 == "GC_LAZY" || x.0 == "GC_CACHE")); c.set("name", " "); assert!(c.env().contains(&("GC_NAME", hle::NAME.into()))) }
    #[test] fn binding_moves_a_key() { let mut c = Config::default(); c.bind(0x20, input::B); let m = c.keys(); assert_eq!(m.iter().filter(|x| x.0 == 0x20).collect::<Vec<_>>(), [&(0x20, input::B)]); assert_eq!(m.iter().filter(|x| x.1 == input::B).count(), 1); assert!(m.contains(&(0x0D, input::A))) }
}
