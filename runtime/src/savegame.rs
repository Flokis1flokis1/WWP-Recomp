//! Save editor: G Coins and unlocking. Every change starts with a backup of the whole save folder.
//!
//! SaveProperty: one 16-byte record per item (i32 id, u8 amount, u8 flags: 1 = received, 2 = new, u8 owned, u8, u64 date), one table per kind, plus the coins.
//! SaveMusic: one 1840-byte record per song (i32 id; +8: known to the game; +0x720: 1 = unlocked, 2 = new).
use std::{collections::BTreeSet, fs, path::{Path, PathBuf}};
const COINS: usize = 0x9b00; const PROPERTY: usize = 42896; const MUSIC: usize = 1_472_000; const SONG: usize = 1840;
pub const MAX_COINS: u32 = 999_999_999;
#[derive(Clone, Copy, PartialEq, Debug)] pub enum Kind { Music, Navigator, Skin, Sound, Avatar, Title, Message }
pub const KINDS: [(Kind, &str); 7] = [(Kind::Music, "Songs"), (Kind::Navigator, "Navigators"), (Kind::Skin, "Skins"), (Kind::Sound, "Sound Effects"), (Kind::Avatar, "Avatars"), (Kind::Title, "Titles"), (Kind::Message, "Messages")];
/// Table file, start in SaveProperty, records, and what the internal names look like.
fn table(k: Kind) -> Option<(&'static str, usize, usize, &'static str)> { Some(match k { Kind::Music => return None, Kind::Avatar => ("player.dat", 0, 500, ""), Kind::Skin => ("skin.dat", 0x1f40, 30, ""), Kind::Title => ("title.dat", 0x2300, 1350, "s"), Kind::Sound => ("se.dat", 0x7760, 350, "se"), Kind::Navigator => ("navigator.dat", 0x8d40, 220, "nv"), Kind::Message => ("message.dat", 0x9b10, 200, "m") }) }

/// Ids of a boot/*.dat table: a big-endian count, then per entry a 32-bit id and its internal name, followed by fields of no interest here.
/// Entries are found by that beginning; the files may have leftovers after the last one, so only `count` are taken.
fn ids(b: &[u8], cap: usize, prefix: &str) -> Vec<usize> {
    let Some(h) = b.get(..2) else { return vec![] }; let count = u16::from_be_bytes([h[0], h[1]]) as usize; let (mut v, mut at) = (vec![], 2);
    while v.len() < count && at + 6 < b.len() {
        let id = u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize; let n = b[at + 4] as usize;
        let name = b.get(at + 5..at + 5 + n).filter(|s| id < cap && n >= 2 && n <= 40 && s.iter().all(u8::is_ascii_graphic) && s.iter().any(u8::is_ascii_alphanumeric)).and_then(|s| std::str::from_utf8(s).ok());
        if name.is_some_and(|s| prefix.is_empty() || s.strip_prefix(prefix).is_some_and(|d| d.len() >= 3 && d.bytes().all(|c| c.is_ascii_digit()))) && !v.contains(&id) { v.push(id); at += 5 + n } else { at += 1 }
    }
    v
}
/// Everything of a kind in the dump: the game and the DLC that is installed.
fn catalog(game: &Path, k: Kind) -> BTreeSet<usize> {
    let Some((file, _, cap, prefix)) = table(k) else { return BTreeSet::new() }; let mut dirs = vec![game.to_path_buf()]; if let Ok(r) = fs::read_dir(game.join("dlc")) { dirs.extend(r.flatten().map(|e| e.path())) }
    dirs.iter().filter_map(|d| fs::read(d.join("romfs").join("boot").join(file)).ok()).flat_map(|b| ids(&b, cap, prefix)).collect()
}

pub struct Save { dir: PathBuf, property: Vec<u8>, music: Vec<u8>, known: Vec<(Kind, BTreeSet<usize>)> }
impl Save {
    pub fn open(dir: &Path, game: &Path) -> Result<Save, String> {
        let get = |n: &str, size: usize| { let b = fs::read(dir.join(n)).map_err(|_| "There is no save yet. Open the game once and come back here.".to_string())?; if b.len() == size { Ok(b) } else { Err(format!("{n} has an unknown size; to be safe, it will not be changed.")) } };
        let (property, music) = (get("SaveProperty", PROPERTY)?, get("SaveMusic", MUSIC)?);
        Ok(Save { dir: dir.into(), property, music, known: KINDS.iter().map(|k| (k.0, catalog(game, k.0))).collect() })
    }
    pub fn coins(&self) -> u32 { u32::from_le_bytes(self.property[COINS..COINS + 4].try_into().unwrap()) }
    pub fn set_coins(&mut self, n: u32) { self.property[COINS..COINS + 4].copy_from_slice(&n.min(MAX_COINS).to_le_bytes()) }
    fn known(&self, k: Kind) -> impl Iterator<Item = usize> + '_ { self.known.iter().filter(move |x| x.0 == k).flat_map(|x| x.1.iter().copied()) }
    /// Songs the game has listed in the save. Numbers from 900 on are the random-song entries and the tutorials.
    fn songs(&self) -> impl Iterator<Item = usize> + '_ { (0..MUSIC / SONG).map(|i| i * SONG).filter(|o| { let id = i32::from_le_bytes(self.music[*o..o + 4].try_into().unwrap()); (1..900).contains(&id) && self.music[o + 8] == 1 }) }
    /// Owned and total.
    pub fn count(&self, k: Kind) -> (usize, usize) { match table(k) {
        None => (self.songs().filter(|o| self.music[o + 0x720] & 1 != 0).count(), self.songs().count()),
        Some((_, at, ..)) => (self.known(k).filter(|i| self.property[at + 16 * i + 6] != 0).count(), self.known(k).count()) } }
    /// Unlocks everything of a kind, as if received at `now`; what was already owned stays as it is. Returns how many changed.
    pub fn unlock(&mut self, k: Kind, now: u64) -> usize {
        let Some((_, at, ..)) = table(k) else { let v: Vec<usize> = self.songs().filter(|o| self.music[o + 0x720] & 1 == 0).collect(); for o in &v { self.music[o + 0x720] |= 1 } return v.len() };
        let v: Vec<usize> = self.known(k).filter(|i| { let r = &self.property[at + 16 * i..][..16]; r[6] == 0 && i32::from_le_bytes(r[..4].try_into().unwrap()) == *i as i32 }).collect();
        for i in &v { let r = &mut self.property[at + 16 * i..][..16]; r[5] |= 1; r[6] = 1; r[8..].copy_from_slice(&now.to_le_bytes()) } v.len()
    }
    /// Writes the changes; if the files changed on disk since they were read, call `open` again first.
    pub fn write(&self) -> Result<(), String> { for (n, b) in [("SaveProperty", &self.property), ("SaveMusic", &self.music)] { replace(&self.dir.join(n), b)? } Ok(()) }
}
/// All or nothing: the old file stays until the new one is complete.
fn replace(p: &Path, b: &[u8]) -> Result<(), String> { let t = p.with_extension("new"); fs::write(&t, b).and_then(|_| fs::rename(&t, p)).map_err(|e| format!("Could not write {}: {e}", p.display())) }
fn copy(from: &Path, to: &Path) -> Result<(), String> { let e = |e: std::io::Error| format!("Could not copy the save: {e}"); fs::create_dir_all(to).map_err(e)?; for f in fs::read_dir(from).map_err(e)?.flatten().filter(|f| f.path().is_file()) { let b = fs::read(f.path()).map_err(e)?; let p = to.join(f.file_name()); replace(&p, &b)?; if fs::read(&p).map_err(e)? != b { return Err("The copy of the save does not match the original.".into()) } } Ok(()) }
/// Copies the save folder to `backups/<stamp>`.
pub fn backup(save: &Path, backups: &Path, stamp: &str) -> Result<PathBuf, String> { let mut p = backups.join(stamp); let mut n = 2; while p.exists() { p = backups.join(format!("{stamp} ({n})")); n += 1 } copy(save, &p)?; Ok(p) }
/// Newest first.
pub fn backups(dir: &Path) -> Vec<String> { let mut v: Vec<String> = fs::read_dir(dir).map(|r| r.flatten().filter(|e| e.path().join("SaveProperty").is_file()).map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default(); v.sort_by(|a, b| b.cmp(a)); v }
/// Puts a backup in place of the save, which must have been backed up by the caller.
pub fn restore(from: &Path, save: &Path) -> Result<(), String> { copy(from, save) }

#[cfg(test)] mod tests {
    use super::*;
    fn entry(id: u32, name: &str) -> Vec<u8> { let mut v = id.to_be_bytes().to_vec(); v.push(name.len() as u8); v.extend(name.as_bytes()); v.extend([0, 0, 0, 7]); v }
    fn file(n: u16, e: &[(u32, &str)]) -> Vec<u8> { let mut v = n.to_be_bytes().to_vec(); for (i, s) in e { v.extend(entry(*i, s)) } v }
    #[test] fn tables() { assert_eq!(ids(&file(3, &[(0, "crab"), (177, "t+pazolite_2d"), (450, "sora"), (3, "sobra")]), 500, ""), [0, 177, 450]); assert_eq!(ids(&file(2, &[(0, "se0000"), (9, "outro"), (4, "se0004")]), 350, "se"), [0, 4]); assert!(ids(&[], 9, "").is_empty() && ids(&[0, 9, 0], 9, "").is_empty()) }
    #[test] fn edits_only_what_was_asked() {
        let d = std::env::temp_dir().join(format!("wwp-save-{}", std::process::id())); let (save, game, bk) = (d.join("save"), d.join("game"), d.join("backups"));
        for p in [save.clone(), game.join("romfs/boot"), game.join("dlc/x/romfs/boot")] { fs::create_dir_all(p).unwrap() }
        let mut p = vec![0u8; PROPERTY]; for (_, at, n, _) in KINDS.iter().filter_map(|k| table(k.0)) { for i in 0..n.min((PROPERTY - at) / 16) { p[at + 16 * i..][..4].copy_from_slice(&(i as u32).to_le_bytes()) } } p[COINS..COINS + 4].copy_from_slice(&50u32.to_le_bytes()); p[6] = 1;
        let mut m = vec![0u8; MUSIC]; for (i, id, f) in [(0, 1u32, 1u8), (1, 101, 2), (2, 953, 2)] { m[i * SONG..][..4].copy_from_slice(&id.to_le_bytes()); m[i * SONG + 8] = 1; m[i * SONG + 0x720] = f }
        fs::write(save.join("SaveProperty"), &p).unwrap(); fs::write(save.join("SaveMusic"), &m).unwrap(); fs::write(save.join("SavePlayer"), b"x").unwrap();
        fs::write(game.join("romfs/boot/player.dat"), file(2, &[(0, "crab"), (5, "ufo")])).unwrap(); fs::write(game.join("dlc/x/romfs/boot/player.dat"), file(1, &[(300, "miku")])).unwrap();
        backup(&save, &bk, "a").unwrap(); let mut s = Save::open(&save, &game).unwrap(); assert_eq!((s.coins(), s.count(Kind::Avatar), s.count(Kind::Music), s.count(Kind::Title)), (50, (1, 3), (1, 2), (0, 0)));
        s.set_coins(u32::MAX); assert_eq!((s.unlock(Kind::Avatar, 9), s.unlock(Kind::Avatar, 9), s.unlock(Kind::Music, 9)), (2, 0, 1)); s.write().unwrap();
        let s = Save::open(&save, &game).unwrap(); assert_eq!((s.coins(), s.count(Kind::Avatar), s.count(Kind::Music)), (MAX_COINS, (3, 3), (2, 2)));
        let q = fs::read(save.join("SaveProperty")).unwrap(); let changed: BTreeSet<usize> = (0..PROPERTY).filter(|i| p[*i] != q[*i]).map(|i| i / 16).collect(); assert_eq!(changed.into_iter().collect::<Vec<_>>(), [5, 300, COINS / 16]); assert_eq!(q[5 * 16..][..16], [5, 0, 0, 0, 0, 1, 1, 0, 9, 0, 0, 0, 0, 0, 0, 0]);
        let n = fs::read(save.join("SaveMusic")).unwrap(); assert_eq!((0..MUSIC).filter(|i| m[*i] != n[*i]).collect::<Vec<_>>(), [SONG + 0x720]);
        backup(&save, &bk, "a").unwrap(); assert_eq!(backups(&bk), ["a (2)", "a"]); restore(&bk.join("a"), &save).unwrap(); assert_eq!(fs::read(save.join("SaveProperty")).unwrap(), p); fs::remove_dir_all(&d).unwrap() }
}
