//! Maxwell shader binary -> GLSL 4.50. Covers the instruction subset the game's shaders use;
//! anything else is reported in `Shader::unknown`.
use std::{collections::{BTreeMap, BTreeSet}, fmt::Write};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stage { Vertex, Geometry, Fragment }
#[derive(Debug)]
pub struct Shader { pub stage: Stage, pub glsl: String, pub cbufs: BTreeMap<u32, u32>, pub textures: BTreeSet<u32>, /// Textures sampled as 2D arrays.
    pub arrays: BTreeSet<u32>, pub unknown: Vec<String>, pub inputs: BTreeSet<u32>, pub outputs: BTreeSet<u32>, /// Reads storage buffers through driver descriptors in c0.
    pub global: bool }
impl Shader {
    /// Adds outputs the next stage reads and this one never writes. The console gives (0, 0, 0, 1); Mesa refuses to link such a pair.
    pub fn provide(&mut self, wanted: &BTreeSet<u32>) {
        for i in wanted { if self.stage == Stage::Fragment || !self.outputs.insert(*i) { continue }
            let decl: String = (0..4).map(|k| format!("layout(location = {i}, component = {k}) out float o{i}_{};\n", ["x", "y", "z", "w"][k])).collect();
            self.glsl = self.glsl.replacen("void main() {\n", &format!("{decl}void main() {{\n"), 1).replacen("  gl_Position = vec4(0, 0, 0, 1);\n", &format!("  gl_Position = vec4(0, 0, 0, 1);\n  o{i}_x = 0.0; o{i}_y = 0.0; o{i}_z = 0.0; o{i}_w = 1.0;\n"), 1) }
    }
}

struct Gen<'a> { code: &'a [u8], consts: &'a [u8], stage: Stage, sph: [u32; 20], cbufs: BTreeMap<u32, u32>, tex: BTreeSet<u32>, tex_type: BTreeMap<u32, &'static str>, unknown: Vec<String>, ins: BTreeSet<u32>, outs: BTreeSet<u32>, regs: BTreeSet<u32>, body: String, global: bool }

fn bits(w: u64, at: u32, n: u32) -> u32 { (w >> at & ((1 << n) - 1)) as u32 }
fn bit(w: u64, at: u32) -> bool { w >> at & 1 != 0 }
fn sx(v: u32, n: u32) -> i32 { ((v << (32 - n)) as i32) >> (32 - n) }
/// Sched control words occupy every fourth slot.
fn next(pc: u32) -> u32 { let n = pc + 8; if n % 32 == 0 { n + 8 } else { n } }
fn norm(pc: u32) -> u32 { if pc % 32 == 0 { pc + 8 } else { pc } }

/// `data` starts at the 0x50-byte shader program header.
/// `consts` is the compiler constant bank (c1), needed for jump tables.
pub fn translate(data: &[u8], consts: &[u8]) -> Result<Shader, String> {
    if data.len() < 0x60 { return Err("truncated shader".into()) }
    let mut sph = [0u32; 20]; for i in 0..20 { sph[i] = u32::from_le_bytes(data[4 * i..4 * i + 4].try_into().unwrap()) }
    let stage = match sph[0] >> 10 & 15 { 1 => Stage::Vertex, 4 => Stage::Geometry, 5 => Stage::Fragment, s => return Err(format!("unsupported stage {s}")) };
    let mut g = Gen { code: &data[0x50..], consts, stage, sph, cbufs: BTreeMap::new(), tex: BTreeSet::new(), tex_type: BTreeMap::new(), unknown: vec![], ins: BTreeSet::new(), outs: BTreeSet::new(), regs: BTreeSet::new(), body: String::new(), global: false };
    g.run()?;
    let glsl = g.finish();
    if g.global { g.unknown.retain(|u| !u.starts_with("IADD.X")) } // only the unused top half of an address
    Ok(Shader { stage, glsl, cbufs: g.cbufs, arrays: g.tex_type.iter().filter(|t| *t.1 == "sampler2DArray").map(|t| *t.0).collect(), textures: g.tex, unknown: g.unknown, inputs: g.ins, outputs: g.outs, global: g.global })
}

impl Gen<'_> {
    fn word(&self, pc: u32) -> Option<u64> { self.code.get(pc as usize..pc as usize + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap())) }
    fn target(pc: u32, w: u64) -> u32 { norm((pc as i32 + 8 + sx(bits(w, 20, 24), 24)) as u32) }

    fn run(&mut self) -> Result<(), String> {
        // Discover reachable instructions and block leaders.
        let (mut seen, mut leaders, mut todo) = (BTreeSet::new(), BTreeSet::from([8u32]), vec![8u32]);
        while let Some(mut pc) = todo.pop() {
            loop {
                if !seen.insert(pc) { break }
                let w = self.word(pc).ok_or("code out of bounds")?; let op = (w >> 48) as u32;
                let always = bits(w, 16, 4) == 7;
                match op >> 4 {
                    0xe24 => { let t = Self::target(pc, w); leaders.insert(t); todo.push(t); leaders.insert(next(pc)); if always { break } }
                    0xe25 => { for t in self.table() { leaders.insert(t); todo.push(t) } leaders.insert(next(pc)); if always { break } }
                    0xe29 | 0xe2a => { let t = Self::target(pc, w); leaders.insert(t); todo.push(t); }
                    0xe30 | 0xe34 | 0xf0f if op != 0xf0f0 => { leaders.insert(next(pc)); if always { break } }
                    _ => {}
                }
                pc = next(pc);
            }
        }
        leaders.retain(|l| seen.contains(l));
        let flow = leaders.len() > 1;
        let mut out = String::new();
        if flow { out += "  int pc = 8; int stk[8]; int sp = 0;\n  for (int guard = 0; guard < 4096; guard++) { switch (pc) {\n" }
        let list: Vec<u32> = seen.iter().copied().collect();
        for (i, &pc) in list.iter().enumerate() {
            if flow && leaders.contains(&pc) { writeln!(out, "  case {pc}: {{").unwrap() }
            let w = self.word(pc).unwrap(); let s = self.insn(pc, w, flow);
            let plain = matches!(w >> 52, 0xe29 | 0xe2a); // SSY and PBK have no predicate field
            let p = if plain { 7 } else { bits(w, 16, 3) }; let neg = !plain && bit(w, 19);
            if !s.is_empty() {
                if p == 7 && !neg { writeln!(out, "    {s}").unwrap() } else if p == 7 { } else { writeln!(out, "    if ({}p{p}) {{ {s} }}", if neg { "!" } else { "" }).unwrap() }
            }
            let nx = list.get(i + 1).copied();
            if flow && nx.map_or(true, |n| leaders.contains(&n) || n != next(pc)) { writeln!(out, "    pc = {}; break; }}", next(pc)).unwrap() }
        }
        if flow { out += "  default: return; } }\n" }
        self.body = out; Ok(())
    }

    fn pre(&self) -> &'static str { match self.stage { Stage::Vertex => "v", Stage::Geometry => "g", _ => "f" } }
    /// Every constant that looks like a code address may be a BRX target.
    fn table(&self) -> Vec<u32> { self.consts.chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).filter(|t| *t >= 8 && t % 8 == 0 && (*t as usize) < self.code.len()).map(norm).collect() }
    fn r(&mut self, n: u32) -> String { if n == 255 { "0u".into() } else { self.regs.insert(n); format!("r{n}") } }
    fn f(&mut self, n: u32) -> String { if n == 255 { "0.0".into() } else { self.regs.insert(n); format!("uintBitsToFloat(r{n})") } }
    fn cb(&mut self, idx: u32, word: u32) -> String { let e = self.cbufs.entry(idx).or_default(); *e = (*e).max(word + 1); format!("{}c{idx}[{}].{}", self.pre(), word / 4, ["x", "y", "z", "w"][word as usize % 4]) }
    fn cbuf_op(&mut self, w: u64) -> String { let (i, o) = (bits(w, 34, 5), bits(w, 20, 14)); self.cb(i, o) }
    /// Operand B, chosen by the encoding family (5x register, 4x cbuf, 3x immediate). `fl`: float.
    fn b(&mut self, w: u64, fl: bool) -> String {
        match w >> 60 {
            5 => { let n = bits(w, 20, 8); if fl { self.f(n) } else { self.r(n) } }
            4 => { let c = self.cbuf_op(w); if fl { format!("uintBitsToFloat({c})") } else { c } }
            _ => { let v = bits(w, 20, 19) ; if fl { lit((v << 12) | (bit(w, 56) as u32) << 31) } else { format!("{}u", v | if bit(w, 56) { 0xfff8_0000 } else { 0 }) } }
        }
    }
    /// Byte, half or whole word of a video-instruction operand.
    fn part(x: &str, s: u32) -> String { match s { 0..=3 => format!("bitfieldExtract({x}, {}, 8)", s * 8), 4 | 5 => format!("bitfieldExtract({x}, {}, 16)", (s - 4) * 16), _ => x.into() } }
    fn mods(s: String, abs: bool, neg: bool) -> String { let s = if abs { format!("abs({s})") } else { s }; if neg { format!("(-{s})") } else { s } }
    fn setf(&mut self, d: u32, e: String, sat: bool) -> String { if d == 255 { return String::new() } self.regs.insert(d); if sat { format!("r{d} = floatBitsToUint(clamp({e}, 0.0, 1.0));") } else { format!("r{d} = floatBitsToUint({e});") } }
    fn seti(&mut self, d: u32, e: String) -> String { if d == 255 { return String::new() } self.regs.insert(d); format!("r{d} = {e};") }
    fn setl(&mut self, d: u32, k: u32) -> String { self.seti(if d == 255 { 255 } else { d + k }, format!("v{k}")) }
    fn pred(w: u64, at: u32) -> String { let (p, n) = (bits(w, at, 3), bit(w, at + 3)); if p == 7 { (!n).to_string() } else { format!("{}p{p}", if n { "!" } else { "" }) } }
    fn bop(op: u32, a: &str, b: &str) -> String { match op { 0 => format!("({a} && {b})"), 1 => format!("({a} || {b})"), _ => format!("({a} != {b})") } }
    fn fcmp(op: u32, a: &str, b: &str) -> String {
        let nan = format!("(isnan({a}) || isnan({b}))");
        match op { 0 => "false".into(), 1..=6 => { let o = ["<", "==", "<=", ">", "!=", ">="][op as usize - 1]; if op == 5 { format!("({a} != {b} && !{nan})") } else { format!("({a} {o} {b})") } }
            7 => format!("!{nan}"), 8 => nan, 9..=14 => format!("({a} {} {b} || {nan})", ["<", "==", "<=", ">", "!=", ">="][op as usize - 9]), _ => "true".into() }
    }
    fn icmp(op: u32, signed: bool, a: &str, b: &str) -> String {
        if op == 0 { return "false".into() } if op == 7 { return "true".into() }
        let o = ["<", "==", "<=", ">", "!=", ">="][op as usize - 1]; if signed { format!("(int({a}) {o} int({b}))") } else { format!("({a} {o} {b})") }
    }
    fn setp(w: u64, cmp: String) -> String {
        let (pb, pa, bop, c) = (bits(w, 0, 3), bits(w, 3, 3), bits(w, 45, 2), Self::pred(w, 39)); let mut s = format!("{{ bool t = {cmp}; bool u = {c}; ");
        if pa != 7 { write!(s, "p{pa} = {}; ", Self::bop(bop, "t", "u")).unwrap() } if pb != 7 { write!(s, "p{pb} = {}; ", Self::bop(bop, "!t", "u")).unwrap() } s + "}"
    }

    fn insn(&mut self, pc: u32, w: u64, flow: bool) -> String {
        let op = (w >> 48) as u32; let (d, a) = (bits(w, 0, 8), bits(w, 8, 8));
        let alu = matches!(op >> 12, 3 | 4 | 5); let sub = op & 0x0ff8; // family-independent opcode
        let imm32 = bits(w, 20, 32);
        // 32-bit immediate forms
        match op >> 8 {
            0x01 if op >> 4 == 0x010 => return self.seti(d, format!("{imm32}u")),
            0x1e | 0x1f => { let x = self.f(a); return self.setf(d, format!("{x} * {}", lit(imm32)), bit(w, 55)) }
            0x08..=0x0b => { let x = Self::mods(self.f(a), bit(w, 54), bit(w, 56)); let y = Self::mods(lit(imm32), bit(w, 57), bit(w, 53)); return self.setf(d, format!("{x} + {y}"), false) }
            0x0c..=0x0f => { let (x, z) = (self.f(a), self.f(d)); let x = Self::mods(x, false, bit(w, 56)); let z = Self::mods(z, false, bit(w, 57)); return self.setf(d, format!("{x} * {} + {z}", lit(imm32)), bit(w, 55)) }
            0x1c | 0x1d => { let x = self.r(a); return self.seti(d, format!("{}{x} + {imm32}u", if bit(w, 56) { "-" } else { "" })) }
            0x04..=0x07 => { let x = self.r(a); let x = if bit(w, 55) { format!("~{x}") } else { x }; let y = if bit(w, 56) { !imm32 } else { imm32 };
                return self.seti(d, match bits(w, 53, 2) { 0 => format!("{x} & {y}u"), 1 => format!("{x} | {y}u"), 2 => format!("{x} ^ {y}u"), _ => format!("{y}u") }) }
            _ => {}
        }
        if alu {
            // FFMA family: B/C placement varies
            if matches!(op >> 7, 0x93 | 0xa3 | 0xb3) || op >> 9 == 0x19 && op >> 7 & 1 == 1 {
                let r39 = bits(w, 39, 8);
                let (x, y, z) = if op >> 7 == 0xa3 { let c = self.cbuf_op(w); (self.f(a), self.f(r39), format!("uintBitsToFloat({c})")) } else { (self.f(a), self.b(w, true), self.f(r39)) };
                let y = Self::mods(y, false, bit(w, 48)); let z = Self::mods(z, false, bit(w, 49));
                return self.setf(d, format!("{x} * {y} + {z}"), bit(w, 50));
            }
            match if op >> 9 == 0x1b { 0xb0 | op >> 4 & 15 } else { op >> 4 & 0xff } {
                0xbb if matches!(op >> 8 & 0xf, 0xb | 6 | 7) => { // FSETP
                    let x = Self::mods(self.f(a), bit(w, 7), bit(w, 43)); let y = Self::mods(self.b(w, true), bit(w, 44), bit(w, 6));
                    return Self::setp(w, Self::fcmp(bits(w, 48, 4), &x, &y));
                }
                0xb6 if matches!(op >> 8 & 0xf, 0xb | 6 | 7) => { let (x, y) = (self.r(a), self.b(w, false)); return Self::setp(w, Self::icmp(bits(w, 49, 3), bit(w, 48), &x, &y)) }
                0xb5 if matches!(op >> 8 & 0xf, 0xb | 6 | 7) => { let (x, y) = (self.r(a), self.b(w, false)); let t = Self::bop(bits(w, 45, 2), &Self::icmp(bits(w, 49, 3), bit(w, 48), &x, &y), &Self::pred(w, 39));
                    return self.seti(d, format!("{t} ? {} : 0u", if bit(w, 44) { "0x3f800000u" } else { "0xffffffffu" })) }
                0xba if matches!(op >> 8 & 0xf, 0xb | 6 | 7) => { let z = self.f(bits(w, 39, 8)); let (x, y) = (self.r(a), self.b(w, false)); let t = Self::fcmp(bits(w, 48, 4), &z, "0.0"); return self.seti(d, format!("{t} ? {x} : {y}")) }
                _ => {}
            }
            if op >> 8 == 0x58 || op >> 8 == 0x48 || op >> 9 == 0x18 { // FSET
                let x = Self::mods(self.f(a), bit(w, 54), bit(w, 43)); let y = Self::mods(self.b(w, true), bit(w, 44), bit(w, 53));
                let t = Self::bop(bits(w, 45, 2), &Self::fcmp(bits(w, 48, 4), &x, &y), &Self::pred(w, 39));
                return self.seti(d, format!("{t} ? {} : 0u", if bit(w, 52) { "0x3f800000u" } else { "0xffffffffu" }));
            }
            let fam = op >> 8 & 0xfe; // 5c/4c/38
            if matches!(fam, 0x5c | 0x4c | 0x38) {
                match sub & 0xf8 {
                    0x00 => { let x = self.r(a); let y = self.b(w, false); let t = if bit(w, 48) { "int" } else { "uint" }; let o = format!("int({y} & 255u)"); // BFE; clamp to the word
                        return self.seti(d, format!("uint(bitfieldExtract({t}({x}), min({o}, 31), clamp(int(({y} >> 8) & 255u), 0, 32 - min({o}, 31))))")) }
                    0x58 => { let x = Self::mods(self.f(a), bit(w, 46), bit(w, 48)); let y = Self::mods(self.b(w, true), bit(w, 49), bit(w, 45)); return self.setf(d, format!("{x} + {y}"), bit(w, 50)) }
                    0x68 => { let x = self.f(a); let y = Self::mods(self.b(w, true), false, bit(w, 48)); let k = [1.0, 0.5, 0.25, 0.125, 8.0, 4.0, 2.0, 1.0][bits(w, 41, 3) as usize];
                        return self.setf(d, if k == 1.0 { format!("{x} * {y}") } else { format!("{x} * {y} * {k:?}") }, bit(w, 50)) }
                    0x60 => { let x = Self::mods(self.f(a), bit(w, 46), bit(w, 48)); let y = Self::mods(self.b(w, true), bit(w, 49), bit(w, 45)); let p = Self::pred(w, 39);
                        return self.setf(d, match p.as_str() { "true" => format!("min({x}, {y})"), "false" => format!("max({x}, {y})"), p => format!("({p} ? min({x}, {y}) : max({x}, {y}))") }, false) }
                    0x98 => { let y = self.b(w, false); return self.seti(d, y) }
                    0x10 => { let x = self.r(a); let y = self.b(w, false); if bit(w, 43) { self.unknown.push(format!("IADD.X {pc:x}")) } return self.seti(d, format!("({}{x}) + ({}{y})", if bit(w, 49) { "-" } else { "" }, if bit(w, 48) { "-" } else { "" })) }
                    0x18 => { let x = self.r(a); let y = self.b(w, false); return self.seti(d, format!("({}({x} << {}u)) + ({}{y})", if bit(w, 49) { "-" } else { "" }, bits(w, 39, 5), if bit(w, 48) { "-" } else { "" })) }
                    0x20 => { let (x, y) = (self.r(a), self.b(w, false)); let p = Self::pred(w, 39); let t = if bit(w, 48) { "int" } else { "uint" }; return self.seti(d, format!("uint({p} ? min({t}({x}), {t}({y})) : max({t}({x}), {t}({y})))")) }
                    0x28 => { let (x, y) = (self.r(a), self.b(w, false)); return self.seti(d, if bit(w, 48) { format!("uint(int({x}) >> min({y}, 31u))") } else { format!("({y} > 31u ? 0u : {x} >> ({y} & 31u))") }) }
                    0x48 => { let (x, y) = (self.r(a), self.b(w, false)); return self.seti(d, format!("({y} > 31u ? 0u : {x} << ({y} & 31u))")) }
                    0x40 => { let x = self.r(a); let y = self.b(w, false); let x = if bit(w, 39) { format!("(~{x})") } else { x }; let y = if bit(w, 40) { format!("(~{y})") } else { y };
                        let v = match bits(w, 41, 2) { 0 => format!("{x} & {y}"), 1 => format!("{x} | {y}"), 2 => format!("{x} ^ {y}"), _ => y };
                        let p = bits(w, 48, 3); if p == 7 { return self.seti(d, v) } // the result can also be tested into a predicate
                        let t = match bits(w, 44, 2) { 0 => "false", 1 => "true", 2 => "v == 0u", _ => "v != 0u" }; return format!("{{ uint v = {v}; {} p{p} = ({t}); }}", self.seti(d, "v".into())) }
                    0xa0 => { let (x, y) = (self.r(a), self.b(w, false)); let p = Self::pred(w, 39); return self.seti(d, format!("{p} ? {x} : {y}")) }
                    0x90 => { let y = Self::mods(self.b(w, true), bit(w, 49), bit(w, 45)); return self.setf(d, y, false) }
                    0xa8 => { let y = Self::mods(self.b(w, true), bit(w, 49), bit(w, 45)); if bits(w, 8, 4) != 0b1010 { self.unknown.push(format!("F2F size {pc:x}")) }
                        let y = match bits(w, 39, 4) { 8 => format!("roundEven({y})"), 9 => format!("floor({y})"), 10 => format!("ceil({y})"), 11 => format!("trunc({y})"), _ => y }; return self.setf(d, y, bit(w, 50)) }
                    0xb0 => { let y = Self::mods(self.b(w, true), bit(w, 49), bit(w, 45)); let y = format!("{}({y})", ["roundEven", "floor", "ceil", "trunc"][bits(w, 39, 2) as usize]);
                        return self.seti(d, if bit(w, 12) { format!("uint(int({y}))") } else { format!("uint(max({y}, 0.0))") }) }
                    0xe0 => { let y = self.b(w, false); if bits(w, 8, 2) != 2 || bit(w, 50) { self.unknown.push(format!("I2I {w:016x}")) } // integer to integer
                        let y = if bits(w, 10, 2) != 2 { let n = 8 << bits(w, 10, 2); let o = bits(w, 41, 2) * 8; if bit(w, 13) { format!("bitfieldExtract(int({y}), {o}, {n})") } else { format!("int(bitfieldExtract({y}, {o}, {n}))") } } else { format!("int({y})") };
                        return self.seti(d, format!("uint({})", Self::mods(y, bit(w, 49), bit(w, 45)))) }
                    0xb8 => { let y = self.b(w, false); let y = if bits(w, 10, 2) != 2 { let n = 8 << bits(w, 10, 2); let o = bits(w, 41, 2) * 8; if bit(w, 13) { format!("bitfieldExtract(int({y}), {o}, {n})") } else { format!("bitfieldExtract({y}, {o}, {n})") } } else if bit(w, 13) { format!("int({y})") } else { y };
                        return self.setf(d, Self::mods(format!("float({y})"), bit(w, 49), bit(w, 45)), false) }
                    _ => {}
                }
            }
            if op & 0xfff8 == 0x5080 {
                let x = Self::mods(self.f(a), bit(w, 46), bit(w, 48));
                let e = match bits(w, 20, 4) { 0 => format!("cos({x})"), 1 => format!("sin({x})"), 2 => format!("exp2({x})"), 3 => format!("log2({x})"), 4 => format!("(1.0 / {x})"), 5 => format!("inversesqrt({x})"), 8 => format!("sqrt({x})"), n => { self.unknown.push(format!("MUFU {n}")); x } };
                return self.setf(d, e, bit(w, 50));
            }
            if op & 0xfff8 == 0x5090 {
                let t = Self::bop(bits(w, 24, 2), &Self::pred(w, 12), &Self::pred(w, 29)); return Self::setp(w, t);
            }
            if op & 0xfff8 == 0x50b0 { return String::new() }
        }
        match op >> 4 {
            0xe24 => { let t = Self::target(pc, w); return format!("pc = {t}; break;") }
            0xe25 => { let x = self.r(a); let o = pc as i32 + 8 + sx(bits(w, 20, 24), 24); return format!("{{ int t = int({x}) + {o}; pc = (t % 32 == 0) ? t + 8 : t; }} break;") }
            0xe29 | 0xe2a => { let t = Self::target(pc, w); return if flow { format!("stk[sp++] = {t};") } else { String::new() } }
            0xe34 => return "pc = stk[--sp]; break;".into(),
            0xf0f if op & 8 != 0 => return "pc = stk[--sp]; break;".into(),
            0xf0f => return String::new(),
            0xe30 => return self.exit(),
            0xe33 => return "discard;".into(),
            _ => {}
        }
        match op & 0xfff8 {
            0xef90 => { let (off, idx, n) = (sx(bits(w, 20, 16), 16), bits(w, 36, 5), if bits(w, 48, 3) == 5 { 2 } else { 1 }); if bits(w, 48, 3) < 4 || bits(w, 48, 3) > 5 { self.unknown.push(format!("LDC size {pc:x}")) }
                let e = self.cbufs.entry(idx).or_default(); if a != 255 { *e = 4096 * 4 } else { *e = (*e).max(off as u32 / 4 + n) }
                let pre = self.pre(); let base = self.r(a); let mut s = String::from("{ "); write!(s, "uint o = ({base} + {}u) >> 2; ", off as u32).unwrap();
                for k in 0..n { write!(s, "uint v{k} = {pre}c{idx}[(o + {k}u) >> 2][(o + {k}u) & 3u]; ").unwrap() } for k in 0..n { s += &self.seti(d + k, format!("v{k}")); s += " " } return s + "}" }
            // Global load. The renderer hands out fake addresses: buffer number in the top four bits, offset below.
            0xeed0 => { let n = match bits(w, 48, 3) { 4 => 1, 5 => 2, 6 => 4, k => { self.unknown.push(format!("LDG size {k}")); 1 } }; self.global = true; let base = self.r(a); let off = sx(bits(w, 20, 24), 24) as u32;
                let mut s = format!("{{ uint o = {base} + {off}u; "); for k in 0..n { write!(s, "uint v{k} = {}ldg(o + {}u); ", self.pre(), 4 * k).unwrap() } for k in 0..n { s += &self.setl(d, k); s.push(' ') } return s + "}" }
            0xefd8 => { let (off, n) = (bits(w, 20, 10), bits(w, 47, 2) + 1); let v = bits(w, 39, 8); let mut s = String::new();
                for k in 0..n { let e = self.input(off + 4 * k, v); s += &self.seti(d + k, e); s.push(' ') } return s }
            0xeff0 => { let (off, n) = (bits(w, 20, 10), bits(w, 47, 2) + 1); let mut s = String::new(); for k in 0..n { let v = self.f(if d == 255 { 255 } else { d + k }); if let Some(o) = self.output(off + 4 * k) { write!(s, "{o} = {v}; ").unwrap() } } return s }
            0xf0c8 => { let e = match bits(w, 20, 8) { 0x11 => "uint(gl_InvocationID)".into(), 0x12 => "0x3f800000u".into(), 0x1d if self.stage == Stage::Geometry => "uint(gl_in.length()) << 16".to_string(), 0x1d | 0x10 => "0u".to_string(), n => { self.unknown.push(format!("S2R {n:#x}")); "0u".into() } }; return self.seti(d, e) }
            0xefd0 => { let x = self.r(a); return self.seti(d, x) }
            0xfbe0 => { let m = bits(w, 39, 2); let mut s = String::new(); if m & 1 != 0 { s += "EmitVertex(); " } if m & 2 != 0 { s += "EndPrimitive();" } return s }
            _ => {}
        }
        if op >> 8 == 0xe0 && self.stage == Stage::Fragment {
            let at = bits(w, 28, 10); let mut e = self.input(at, 255);
            let g = (at >= 0x80 && at < 0x280).then(|| (at - 0x80) / 4);
            if let Some(g) = g { if self.interp(g) == 2 { e = format!("floatBitsToUint(uintBitsToFloat({e}) * gl_FragCoord.w)") } }
            let mut v = format!("uintBitsToFloat({e})");
            if bits(w, 54, 2) == 1 { let m = self.f(bits(w, 20, 8)); v = format!("{v} * {m}") }
            return self.setf(d, v, bit(w, 51));
        }
        if op >> 8 == 0x5f && bit(w, 50) && op & 3 == 0 { // VMAD, unsigned; used to turn a vertex number into a handle
            let (x, y, z) = (self.r(a), self.r(bits(w, 20, 8)), self.r(bits(w, 39, 8))); return self.seti(d, format!("{} * {} + {z}", Self::part(&x, bits(w, 36, 3)), Self::part(&y, bits(w, 28, 3))));
        }
        if op >> 4 == 0x50f && op & 3 == 0 { // VSETP, unsigned
            let x = self.r(a); let x = Self::part(&x, bits(w, 36, 3)); let y = if bit(w, 50) { let y = self.r(bits(w, 20, 8)); Self::part(&y, bits(w, 28, 3)) } else { format!("{}u", bits(w, 20, 16)) };
            let (pb, pa, t, u) = (bits(w, 0, 3), bits(w, 3, 3), Self::icmp(bits(w, 43, 3), false, &x, &y), Self::pred(w, 39)); let o = bits(w, 45, 2);
            let mut s = format!("{{ bool t = {t}; bool u = {u}; "); if pa != 7 { write!(s, "p{pa} = {}; ", Self::bop(o, "t", "u")).unwrap() } if pb != 7 { write!(s, "p{pb} = {}; ", Self::bop(o, "!t", "u")).unwrap() } return s + "}";
        }
        if op & 0xfff8 == 0xdf48 { // TXQ dimensions
            let id = bits(w, 36, 13); self.tex.insert(id); self.tex_type.entry(id).or_insert("sampler2D"); let (m, l) = (bits(w, 31, 4), self.r(a)); let mut s = format!("{{ ivec2 z = textureSize(t{id}, int({l})); "); let mut k = 0;
            for (i, e) in ["uint(z.x)", "uint(z.y)", "1u", "uint(textureQueryLevels(TT))"].iter().enumerate() { if m >> i & 1 != 0 { s += &self.seti(d + k, e.replace("TT", &format!("t{id}"))); s.push(' '); k += 1 } } return s + "}";
        }
        if op >> 9 == 0x1d { // VMNMX on whole words, second operation min (5) or max (6) with C
            let (x, y, z) = (self.r(a), self.r(bits(w, 20, 8)), self.r(bits(w, 39, 8))); let o = |m: bool| if m { "max" } else { "min" };
            return match bits(w, 51, 3) { n @ (5 | 6) => self.seti(d, format!("uint({}({}(int({x}), int({y})), int({z})))", o(n == 6), o(bit(w, 56)))), n => { self.unknown.push(format!("VMNMX {n}")); String::new() } };
        }
        if op >> 9 == 0x6c { return self.texs(w) }
        self.unknown.push(format!("{w:016x}@{pc:x}")); String::new()
    }

    fn texs(&mut self, w: u64) -> String {
        let (d0, d1, a, b) = (bits(w, 0, 8), bits(w, 28, 8), bits(w, 8, 8), bits(w, 20, 8)); let id = bits(w, 36, 13); self.tex.insert(id);
        let (fa, fb) = (self.f(a), self.f(b)); let fa1 = self.f(if a == 255 { 255 } else { a + 1 });
        let (ty, e) = match bits(w, 53, 4) {
            1 => ("sampler2D", format!("texture(t{id}, vec2({fa}, {fb}))")), 2 => ("sampler2D", format!("textureLod(t{id}, vec2({fa}, {fb}), 0.0)")),
            3 => ("sampler2D", format!("textureLod(t{id}, vec2({fa}, {fa1}), {fb})")), 7 => ("sampler2DArray", format!("texture(t{id}, vec3({fa1}, {fb}, float(floatBitsToUint({fa}) & 0xffffu)))")), 8 => ("sampler2DArray", format!("textureLod(t{id}, vec3({fa1}, {fb}, float(floatBitsToUint({fa}) & 0xffffu)), 0.0)")), 10 => ("sampler3D", format!("texture(t{id}, vec3({fa}, {fa1}, {fb}))")), 12 => ("samplerCube", format!("texture(t{id}, vec3({fa}, {fa1}, {fb}))")),
            n => { self.unknown.push(format!("TEXS {n}")); ("sampler2D", "vec4(0)".into()) } };
        self.tex_type.insert(id, ty);
        let sw = bits(w, 50, 3) as usize; let sel: &[u8] = if d1 == 255 { [&b"x"[..], b"y", b"z", b"w", b"xy", b"xw", b"yw", b"zw"][sw] } else { [&b"xyz"[..], b"xyw", b"xzw", b"yzw", b"xyzw", b"xyzw", b"xyzw", b"xyzw"][sw] };
        let mut s = format!("{{ vec4 t = {e}; ");
        for (k, ch) in sel.iter().enumerate() { let r = if k < 2 { d0 + k as u32 } else { d1 + k as u32 - 2 }; s += &self.setf(r, format!("t.{}", *ch as char), false); s.push(' ') }
        s + "}"
    }
    /// SPH pixel imap: 0 unused, 1 constant, 2 perspective, 3 screen linear.
    fn interp(&self, comp: u32) -> u32 { let bit = 6 * 32 + comp * 2; self.sph[(bit / 32) as usize] >> (bit % 32) & 3 }
    fn input(&mut self, off: u32, vtx: u32) -> String {
        let c = ["x", "y", "z", "w"][(off / 4 % 4) as usize];
        match off {
            0x70..=0x7f if self.stage == Stage::Fragment => format!("floatBitsToUint(gl_FragCoord.{c})"),
            0x70..=0x7f => { let v = self.r(vtx); format!("floatBitsToUint(gl_in[{v}].gl_Position.{c})") }
            0x80..=0x27f => { let i = (off - 0x80) / 16; self.ins.insert(i); match self.stage { Stage::Vertex => format!("floatBitsToUint(a{i}.{c})"), Stage::Fragment => format!("floatBitsToUint(v{i}_{c})"), _ => { let v = self.r(vtx); format!("floatBitsToUint(v{i}_{c}[{v}])") } } }
            0x2f8 => "uint(gl_InstanceID)".into(), 0x2fc => "uint(gl_VertexID)".into(), 0x3fc => "(gl_FrontFacing ? 0xffffffffu : 0u)".into(),
            _ => { self.unknown.push(format!("input {off:#x}")); "0u".into() }
        }
    }
    fn output(&mut self, off: u32) -> Option<String> {
        let c = ["x", "y", "z", "w"][(off / 4 % 4) as usize];
        match off { 0x70..=0x7f => Some(format!("gl_Position.{c}")), 0x6c => Some("gl_PointSize".into()), 0x80..=0x27f => { let i = (off - 0x80) / 16; self.outs.insert(i); Some(format!("o{i}_{c}")) } _ => { self.unknown.push(format!("output {off:#x}")); None } }
    }
    fn exit(&mut self) -> String {
        if self.stage != Stage::Fragment { return "return;".into() }
        let (map, mut r, mut s) = (self.sph[18], 0, String::new());
        for t in 0..8 { let m = map >> (4 * t) & 15; for k in 0..4 { if m >> k & 1 != 0 { let v = self.f(r); self.outs.insert(t); write!(s, "f{t}.{} = {v}; ", ["x", "y", "z", "w"][k]).unwrap(); r += 1 } } }
        if self.sph[19] & 2 != 0 { let v = self.f(r + (self.sph[19] & 1)); write!(s, "gl_FragDepth = {v}; ").unwrap() }
        s + "return;"
    }

    fn finish(&mut self) -> String {
        let mut s = String::from("#version 450 core\n");
        let st = match self.stage { Stage::Vertex => 0, Stage::Geometry => 1, Stage::Fragment => 2 };
        if self.stage == Stage::Geometry {
            let out = match self.sph[3] >> 24 & 15 { 1 => "points", 6 => "line_strip", _ => "triangle_strip" }; let inp = "INPUT_PRIMITIVE";
            writeln!(s, "layout({inp}) in;\nlayout({out}, max_vertices = {}) out;", (self.sph[4] & 0xfff).max(1)).unwrap();
        }
        for (i, n) in &self.cbufs { writeln!(s, "layout(std140, binding = {}) uniform C{st}_{i} {{ uvec4 {}c{i}[{}]; }};", st * 14 + i, self.pre(), n.div_ceil(4).max(1)).unwrap() }
        for (k, i) in self.tex.iter().enumerate() { writeln!(s, "layout(binding = {}) uniform {} t{i};", st * 16 + k as u32, self.tex_type[i]).unwrap() }
        if self.global { let p = self.pre(); for i in 0..4 { writeln!(s, "layout(std430, binding = {}) readonly buffer S{st}_{i} {{ uint {p}s{i}[]; }};", st * 4 + i).unwrap() }
            writeln!(s, "uint {p}ldg(uint a) {{ uint o = (a & 0x0fffffffu) >> 2; switch (a >> 28) {{ case 0u: return {p}s0[o]; case 1u: return {p}s1[o]; case 2u: return {p}s2[o]; case 3u: return {p}s3[o]; }} return 0u; }}").unwrap() }
        for i in &self.ins { if self.stage == Stage::Vertex { writeln!(s, "layout(location = {i}) in vec4 a{i};").unwrap() } else {
            for k in 0..4u32 { let has = |q| (0..4).any(|k| self.interp(i * 4 + k) == q); let q = if self.stage == Stage::Fragment { if has(1) { "flat " } else if has(3) { "noperspective " } else { "smooth " } } else { "" };
                writeln!(s, "layout(location = {i}, component = {k}) {q}in float v{i}_{}{};", ["x", "y", "z", "w"][k as usize], if self.stage == Stage::Geometry { "[]" } else { "" }).unwrap() } } }
        for i in &self.outs { if self.stage == Stage::Fragment { writeln!(s, "layout(location = {i}) out vec4 f{i};").unwrap() } else { for k in 0..4 { writeln!(s, "layout(location = {i}, component = {k}) out float o{i}_{};", ["x", "y", "z", "w"][k]).unwrap() } } }
        if self.stage != Stage::Fragment { s += "out gl_PerVertex { vec4 gl_Position; float gl_PointSize; };\n" }
        if self.stage == Stage::Geometry { s += "in gl_PerVertex { vec4 gl_Position; float gl_PointSize; } gl_in[];\n" }
        s += "void main() {\n"; for r in &self.regs { writeln!(s, "  uint r{r} = 0u;").unwrap() } s += "  bool p0 = false, p1 = false, p2 = false, p3 = false, p4 = false, p5 = false, p6 = false;\n";
        if self.stage != Stage::Fragment { s += "  gl_Position = vec4(0, 0, 0, 1);\n"; for i in &self.outs { writeln!(s, "  o{i}_x = 0.0; o{i}_y = 0.0; o{i}_z = 0.0; o{i}_w = 1.0;").unwrap() } }
        else { for i in &self.outs { writeln!(s, "  f{i} = vec4(0, 0, 0, 1);").unwrap() } }
        s + &self.body + "}\n"
    }
}
fn lit(b: u32) -> String { let f = f32::from_bits(b); if f.is_finite() && (f == 0.0 && b == 0 || f.abs() > 1e-30) { format!("{f:?}").replace("e", "e") } else { format!("uintBitsToFloat({b}u)") } }

#[cfg(test)] mod tests {
    use super::*;
    /// Header plus instructions, with a sched word before every group of three.
    fn build(stage: u32, set: &[(usize, u32)], code: &[u64]) -> Vec<u8> {
        let mut h = [0u32; 20]; h[0] = stage << 10; for (i, v) in set { h[*i] = *v } let mut d: Vec<u8> = h.iter().flat_map(|x| x.to_le_bytes()).collect();
        for c in code.chunks(3) { d.extend([0; 8]); for i in 0..3 { d.extend(c.get(i).copied().unwrap_or(0x50b0_0000_0007_0f00).to_le_bytes()) } } d
    }
    const EXIT: u64 = 0xe300_0000_0007_000f;
    #[test] fn fragment_writes_colour() { let s = translate(&build(5, &[(18, 0xf)], &[0x0103_f800_0007_f000, EXIT]), &[]).unwrap();
        assert!(s.unknown.is_empty(), "{:?}", s.unknown); assert!(s.glsl.contains("r0 = 1065353216u;")); assert!(s.glsl.contains("f0.x = uintBitsToFloat(r0);")); assert_eq!(s.outputs, BTreeSet::from([0])) }
    #[test] fn branches_become_a_switch() { let s = translate(&build(1, &[], &[0xe240_0000_0080_000f, EXIT, EXIT]), &[]).unwrap(); assert!(s.unknown.is_empty()); assert!(s.glsl.contains("if (p0) { pc = 24; break; }"), "{}", s.glsl) }
    #[test] fn vertex_count_checks() { let s = translate(&build(4, &[], &[0xf0c8_0000_01d7_0000, 0x5f04_0380_2007_0007, 0x50f0_1ba0_0017_0007, 0x50f4_1ba0_6ff7_000f, EXIT]), &[]).unwrap(); assert!(s.unknown.is_empty(), "{:?}", s.unknown);
        assert!(s.glsl.contains("bool t = (bitfieldExtract(r0, 16, 8) <= 1u)"), "{}", s.glsl); assert!(s.glsl.contains("r7 = bitfieldExtract(r0, 0, 8) * bitfieldExtract(r0, 16, 8) + r7;"), "{}", s.glsl) }
    #[test] fn global_load() { let s = translate(&build(1, &[], &[0xeed5_a000_0107_0808, EXIT]), &[]).unwrap(); assert!(s.global && s.unknown.is_empty(), "{:?}", s.unknown); assert!(s.glsl.contains("uint o = r8 + 16u; uint v0 = vldg(o + 0u); uint v1 = vldg(o + 4u); r8 = v0; r9 = v1;"), "{}", s.glsl) }
    #[test] fn logic_sets_a_predicate() { let s = translate(&build(1, &[], &[0x3840_3000_0027_0cff, 0x5c47_0000_0017_0002, EXIT]), &[]).unwrap(); assert!(s.unknown.is_empty(), "{:?}", s.unknown);
        assert!(s.glsl.contains("{ uint v = r12 & 2u;  p0 = (v != 0u); }"), "{}", s.glsl); assert!(s.glsl.contains("r2 = r0 & r1;"), "{}", s.glsl) }
    #[test] fn missing_outputs_are_added_once() { let mut s = translate(&build(1, &[], &[EXIT]), &[]).unwrap(); s.provide(&BTreeSet::from([2])); s.provide(&BTreeSet::from([2]));
        assert_eq!(s.glsl.matches("layout(location = 2, component = 3) out float o2_w;").count(), 1, "{}", s.glsl); assert_eq!(s.glsl.matches("o2_w = 1.0;").count(), 1); assert!(s.glsl.find("out float o2_w").unwrap() < s.glsl.find("void main").unwrap()) }
    #[test] fn unknown_is_reported() { assert_eq!(translate(&build(1, &[], &[0xffff_0380_2007_0007, EXIT]), &[]).unwrap().unknown.len(), 1) }
    #[test] fn truncated_is_an_error() { assert!(translate(&[0; 16], &[]).is_err()) }
}
