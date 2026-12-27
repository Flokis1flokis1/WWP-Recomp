//! Stamp of the translator (to know when `gen/` is out of date) and the program's icon, version and manifest.
use std::{env, fs, path::PathBuf};
fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join(".."); let mut h = 0xcbf29ce484222325u64;
    for f in ["translator/src/lib.rs", "a64/src/lib.rs", "a64/src/nso.rs", "a64/src/interp.rs", "hooks.txt"] { let p = root.join(f); println!("cargo:rerun-if-changed={}", p.display()); for b in fs::read(&p).unwrap() { if b != b'\r' { h = (h ^ b as u64).wrapping_mul(0x100000001b3) } } }
    println!("cargo:rustc-env=GC_STAMP={h:016x}"); println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()); fs::write(out.join("icon.bin"), icon(64)).unwrap(); // for the windows on Linux
    if env::var_os("CARGO_CFG_WINDOWS").is_some() { let o = out.join("resources.o"); fs::write(&o, object()).unwrap(); println!("cargo:rustc-link-arg-bins={}", o.display()) }
}
/// The icon: a track with its target, on a blue to pink square. BGRA, bottom-up.
fn icon(n: usize) -> Vec<u8> {
    let mut v = vec![]; let u = 1.0 / n as f32; let cover = |d: f32| (0.5 - d / u).clamp(0.0, 1.0);
    for y in (0..n).rev() { for x in 0..n { let (px, py) = ((x as f32 + 0.5) * u, (y as f32 + 0.5) * u);
        let (qx, qy) = ((px - 0.5).abs() - 0.26, (py - 0.5).abs() - 0.26); let d = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - 0.22; let a = cover(d);
        let t = (px + py) / 2.0; let mut c = [40.0 + 215.0 * t, 110.0 - 40.0 * t, 240.0 - 60.0 * t]; let mut mix = |k: f32, w: [f32; 3]| for i in 0..3 { c[i] += (w[i] - c[i]) * k };
        let track = |x: f32| 0.5 + 0.2 * (x * 7.0 + 0.6).sin(); let slope = 1.4 * (px * 7.0 + 0.6).cos(); mix(cover((py - track(px)).abs() / (1.0 + slope * slope).sqrt() - 0.035), [255.0; 3]);
        let r = ((px - 0.64).powi(2) + (py - track(0.64)).powi(2)).sqrt(); mix(cover(r - 0.21), [24.0, 28.0, 60.0]); mix(cover((r - 0.165).abs() - 0.03), [255.0; 3]); mix(cover(r - 0.075), [255.0, 214.0, 70.0]);
        v.extend([c[2] as u8, c[1] as u8, c[0] as u8, (a * 255.0) as u8]) } }
    v
}
fn object() -> Vec<u8> {
    let w16 = |v: &mut Vec<u8>, x: usize| v.extend((x as u16).to_le_bytes()); let w32 = |v: &mut Vec<u8>, x: usize| v.extend((x as u32).to_le_bytes());
    let sizes = [16, 24, 32, 48, 64, 256]; let mut items: Vec<(usize, usize, Vec<u8>)> = vec![]; let mut group = vec![]; for x in [0, 1, sizes.len()] { w16(&mut group, x) }
    for (i, n) in sizes.into_iter().enumerate() {
        let mut b = vec![]; for x in [40, n, 2 * n] { w32(&mut b, x) } w16(&mut b, 1); w16(&mut b, 32); for _ in 0..6 { w32(&mut b, 0) } b.extend(icon(n)); b.extend(vec![0; n.div_ceil(32) * 4 * n]);
        group.extend([n as u8, n as u8, 0, 0, 1, 0, 32, 0]); w32(&mut group, b.len()); w16(&mut group, i + 1); items.push((3, i + 1, b)) }
    items.push((14, 1, group));
    // VS_VERSIONINFO: size, value size, type, name, value, children; everything on 4-byte boundaries.
    fn node(name: &str, text: bool, value: &[u8], kids: &[Vec<u8>]) -> Vec<u8> { let mut v = vec![0, 0]; let n = if text { value.len() / 2 } else { value.len() }; v.extend((n as u16).to_le_bytes()); v.extend((text as u16).to_le_bytes()); v.extend(name.encode_utf16().chain([0]).flat_map(u16::to_le_bytes)); let pad = |v: &mut Vec<u8>| while v.len() % 4 != 0 { v.push(0) }; pad(&mut v); v.extend(value); for k in kids { pad(&mut v); v.extend(k) } let n = v.len() as u16; v[..2].copy_from_slice(&n.to_le_bytes()); v }
    let text = |k: &str, s: &str| node(k, true, &s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect::<Vec<_>>(), &[]);
    let mut fixed = vec![]; for x in [0xFEEF04BDusize, 0x10000, 0x10001, 0, 0x10001, 0, 0x3f, 0, 0x40004, 1, 0, 0, 0] { w32(&mut fixed, x) }
    let strings = node("040904B0", true, &[], &[text("FileDescription", "WWP Recomp"), text("ProductName", "WWP Recomp"), text("FileVersion", "1.1.0"), text("ProductVersion", "1.1.0"), text("OriginalFilename", "WWP Recomp.exe")]);
    items.push((16, 1, node("VS_VERSION_INFO", false, &fixed, &[node("StringFileInfo", true, &[], &[strings]), node("VarFileInfo", true, &[], &[node("Translation", false, &[0x09, 4, 0xB0, 4], &[])])])));
    items.push((24, 1, br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0"><trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges><requestedExecutionLevel level="asInvoker" uiAccess="false"/></requestedPrivileges></security></trustInfo><application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings><dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true</dpiAware></windowsSettings></application><compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application><supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/></application></compatibility></assembly>"#.to_vec()));
    // Three directory levels (type, id, language), then the data descriptions, then the data.
    let types: Vec<usize> = { let mut t: Vec<usize> = items.iter().map(|i| i.0).collect(); t.dedup(); t }; let n = items.len();
    let l1 = 16 + 8 * types.len(); let l2 = types.len() * 16 + 8 * n; let l3 = 24 * n; let data = l1 + l2 + l3; let dir = |v: &mut Vec<u8>, k: usize| { v.extend([0; 12]); w16(v, 0); w16(v, k) };
    let mut s = vec![]; dir(&mut s, types.len()); let mut at = l1; for t in &types { w32(&mut s, *t); w32(&mut s, at | 1 << 31); at += 16 + 8 * items.iter().filter(|i| i.0 == *t).count() }
    let mut k = 0; for t in &types { let v: Vec<_> = items.iter().filter(|i| i.0 == *t).collect(); dir(&mut s, v.len()); for i in v { w32(&mut s, i.1); w32(&mut s, (l1 + l2 + 24 * k) | 1 << 31); k += 1 } }
    for i in 0..n { dir(&mut s, 1); w32(&mut s, 0x409); w32(&mut s, data + 16 * i) }
    let mut p = data + 16 * n; let mut fix = vec![]; for i in &items { fix.push(s.len()); w32(&mut s, p); w32(&mut s, i.2.len()); w32(&mut s, 0); w32(&mut s, 0); p += i.2.len().next_multiple_of(8) }
    for i in &items { s.extend(&i.2); s.resize(s.len().next_multiple_of(8), 0) }
    // COFF: one section, one symbol for its start, one relocation (address relative to the image) per item.
    let mut o = vec![]; let rel = 60 + s.len(); w16(&mut o, 0x8664); w16(&mut o, 1); w32(&mut o, 0); w32(&mut o, rel + 10 * n); w32(&mut o, 1); w16(&mut o, 0); w16(&mut o, 0);
    o.extend(b".rsrc\0\0\0"); for x in [0, 0, s.len(), 60, rel, 0] { w32(&mut o, x) } w16(&mut o, n); w16(&mut o, 0); w32(&mut o, 0x4030_0040); o.extend(&s);
    for f in fix { w32(&mut o, f); w32(&mut o, 0); w16(&mut o, 3) }
    o.extend(b".rsrc\0\0\0"); w32(&mut o, 0); w16(&mut o, 1); w16(&mut o, 0); o.extend([3, 0]); w32(&mut o, 4); o
}
