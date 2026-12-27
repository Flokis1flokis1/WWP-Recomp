//! translator <exefs dir> <gen dir>: writes code.bin, map.bin and hooks.txt.
use std::{fs, path::Path};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 3 { eprintln!("usage: translator <exefs folder> <gen folder>"); std::process::exit(2) }
    let rules = fs::read_to_string("hooks.txt").expect("run it in the project folder"); let gen = Path::new(&a[2]);
    let o = translator::translate(Path::new(&a[1]), &rules, &mut |_, s| if !s.is_empty() { println!("{s}") }).unwrap_or_else(|x| { eprintln!("error: {x}"); std::process::exit(1) });
    fs::create_dir_all(gen).unwrap(); for (n, b) in o.files() { fs::write(gen.join(n), b).unwrap() }
}
