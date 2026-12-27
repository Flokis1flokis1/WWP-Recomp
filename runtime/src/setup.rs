//! Recompiling: checks the user's dump and translates its code into `gen/`.
use a64::nso::Nso;
use std::{fs, path::Path};
/// Function names replaced by the runtime; part of the program, so that it works without the project folder.
const RULES: &str = include_str!("../../hooks.txt");
/// Identifies the translator that made `gen/`: another one means translating again. Computed by build.rs from its sources.
const STAMP: &str = env!("GC_STAMP");
/// Hash of the module id of `main` in version 1.0.22 (only the hash: nothing of the game is kept here). The hooks and the save editor were made for it.
const MAIN: u64 = 0x97a0bf855b9d2027;
fn hash(b: &[u8]) -> u64 { b.iter().fold(0xcbf29ce484222325, |h, x| (h ^ *x as u64).wrapping_mul(0x100000001b3)) }

pub struct Check { pub items: Vec<(&'static str, bool)>, pub dlc: usize, pub ok: bool }
/// What is missing in a dump folder.
pub fn check(d: &Path) -> Check {
    let code = ["main", "sdk", "rtld", "subsdk0"].iter().all(|f| d.join("exefs").join(f).is_file()); let data = d.join("romfs").join("boot").join("player.dat").is_file() && d.join("romfs").join("sound").is_dir();
    let version = code && read_id(&d.join("exefs").join("main")).is_some_and(|i| hash(&i) == MAIN);
    let dlc = fs::read_dir(d.join("dlc")).map_or(0, |r| r.flatten().filter(|e| e.path().join("romfs").is_dir()).count());
    let items = vec![("Game code (exefs folder)", code), ("Game data (romfs folder)", data), ("Version 1.0.22", version)]; Check { ok: items.iter().all(|i| i.1), items, dlc }
}
/// The id sits in the header, before the compressed code.
fn read_id(p: &Path) -> Option<[u8; 32]> { use std::io::Read; let mut b = [0; 0x60]; fs::File::open(p).ok()?.read_exact(&mut b).ok()?; (b[..4] == *b"NSO0").then(|| b[0x40..].try_into().unwrap()) }
pub fn ready(gen: &Path) -> bool { fs::read_to_string(gen.join("version.txt")).is_ok_and(|s| s.trim() == STAMP) && ["code.bin", "map.bin", "hooks.txt"].iter().all(|f| gen.join(f).is_file()) }
/// Translated before, by another version of the translator.
pub fn stale(gen: &Path) -> bool { gen.join("version.txt").is_file() && !ready(gen) }
/// Translates the dump `d` into `gen`. `step` receives how far it is (0 to 1) and what it is doing.
pub fn recompile(d: &Path, gen: &Path, step: &mut dyn FnMut(f32, &str)) -> Result<(), String> {
    step(0.0, "Checking your copy of the game..."); let c = check(d); if let Some((n, _)) = c.items.iter().find(|i| !i.1) { return Err(format!("Not found: {n}.\nFolder: {}", d.display())) }
    Nso::load(&d.join("exefs").join("main")).map_err(|e| format!("There is a problem with exefs/main: {e}"))?;
    let names = ["the loader", "the game", "the video libraries", "the system libraries"]; step(0.05, &format!("Translating {}...", names[0]));
    let o = translator::translate(&d.join("exefs"), RULES, &mut |k, _| if k < 4 { step(0.05 + 0.2 * k as f32, &format!("Translating {}...", names[k])) })?;
    let e = |e: std::io::Error| format!("Could not write to {}: {e}", gen.display()); fs::create_dir_all(gen).map_err(e)?;
    // The mark goes last: without it the folder does not count as ready.
    let mark = gen.join("version.txt"); if mark.exists() { fs::remove_file(&mark).map_err(e)? }
    let files = o.files(); for (k, (n, b)) in files.iter().enumerate() { step(0.85 + 0.04 * k as f32, &format!("Writing {n}...")); fs::write(gen.join(n), b).map_err(e)? }
    step(0.97, "Checking the result..."); for (n, b) in files { if fs::read(gen.join(n)).map_err(e)? != b { return Err(format!("{n} was not written correctly. Check the disk and try again.")) } }
    fs::write(mark, STAMP).map_err(e)?; step(1.0, "Done!"); Ok(())
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn an_empty_folder_is_refused() { let d = std::env::temp_dir().join(format!("wwp-empty-{}", std::process::id())); fs::create_dir_all(&d).unwrap(); let c = check(&d); assert!(!c.ok && c.dlc == 0); assert!(recompile(&d, &d.join("gen"), &mut |_, _| ()).is_err()); assert!(!d.join("gen").exists() && !ready(&d) && !stale(&d)); fs::write(d.join("version.txt"), "old").unwrap(); assert!(stale(&d) && !ready(&d)); fs::remove_file(d.join("version.txt")).unwrap(); fs::remove_dir(&d).unwrap() }
}
