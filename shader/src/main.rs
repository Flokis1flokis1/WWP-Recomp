//! shader <file.bnsh...>: translate every shader found (SPH magic scan) and list gaps.
fn main() {
    let show = std::env::var_os("SHOW").is_some();
    for p in std::env::args().skip(1) { let d = std::fs::read(&p).unwrap();
        for i in (0..d.len().saturating_sub(0x100)).step_by(16) { if d[i..i + 4] == 0x12345678u32.to_le_bytes() {
            let n = std::path::Path::new(&p).file_name().unwrap().to_string_lossy().into_owned();
            let w = |o: usize| u32::from_le_bytes(d[o..o + 4].try_into().unwrap()) as usize; // control blocks come in the same order
            let nth = (0..i).step_by(16).filter(|o| w(*o) == 0x12345678).count(); let c = (0..d.len() - 0x710).step_by(8).filter(|o| w(*o) == 0x98761234).nth(nth).unwrap();
            let k = i + w(c + 0x700); match shader::translate(&d[i + 0x30..], &d[k..k + w(c + 0x6fc)]) { Ok(s) => { println!("{n} {i:#x} {:?} cbuf={:?} tex={:x?} in={:?} out={:?} {}", s.stage, s.cbufs, s.textures, s.inputs, s.outputs, if s.unknown.is_empty() { "ok".into() } else { format!("FALTA {:?}", s.unknown) }); if show { println!("{}", s.glsl) } } Err(e) => println!("{n} {i:#x} error {e}") }
        } }
    }
}
