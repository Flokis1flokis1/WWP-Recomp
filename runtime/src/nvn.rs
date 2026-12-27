//! NVN driver front end: keeps object state, records command buffers and hands them to the render thread.
use crate::{call, log, place, render::{self, Cmd, Map, Obj, Op, Tables}};
use a64::Ctx;
use std::{sync::atomic::Ordering::SeqCst, sync::Mutex, time::{Duration, Instant}};
pub const STUBS: u64 = 0x60_0000_0000;
#[derive(Clone, Default)] struct CmdBuf { mem: [u64; 4], area: (u64, u64), cb: u64, cbd: u64, rec: Vec<Cmd>, blob: Vec<u8> }
struct List { rec: Vec<Cmd>, blob: Vec<u8>, used: u64, area: (u64, u64) }
#[derive(Default)] struct St { names: Vec<&'static str>, hot: Vec<Option<Hot>>, calls: Vec<u64>, t: Tables, bufs: Map<u64, CmdBuf>, lists: Map<u64, List>, order: std::collections::VecDeque<u64>, screen: Vec<u64>, gen: u64, next: Option<Instant>, frames: u64, handles: u64 }
static S: Mutex<Option<St>> = Mutex::new(None);
fn st<R>(f: impl FnOnce(&mut St) -> R) -> R { f(S.lock().unwrap().get_or_insert_with(Default::default)) }
fn stub(name: &str) -> u64 { st(|s| { let i = s.names.iter().position(|n| *n == name).unwrap_or_else(|| { let n: &'static str = String::from(name).leak(); s.names.push(n); s.hot.push(hot_id(n)); s.calls.push(0); s.names.len() - 1 }); STUBS + 16 * i as u64 }) }
pub fn summary() { st(|s| { let mut v: Vec<_> = s.names.iter().zip(&s.calls).filter(|x| *x.1 > 0).collect(); v.sort_by_key(|x| std::cmp::Reverse(x.1)); log!("nvn: {} frames; {} functions requested, {} used: {}", s.frames, s.names.len(), v.len(), v.iter().map(|x| format!("{}={}", &x.0[3..], x.1)).collect::<Vec<_>>().join(" ")) }) }
unsafe fn cs(p: u64) -> String { std::ffi::CStr::from_ptr(p as *const i8).to_string_lossy().into_owned() }
pub unsafe fn bootstrap(c: &mut Ctx) { c.x[0] = stub(&cs(c.x[0])) }

fn storage(o: &Obj) -> u64 { if o.stride != 0 { return (o.stride as u64 * o.h as u64).next_multiple_of(0x1000) } let (b, e) = render::layout(o.fmt); let (mut w, mut h) = (o.w.max(1) as u64, o.h.max(1) as u64); let mut t = 0; for _ in 0..o.levels.max(1) { t += (w.div_ceil(e) * b).next_multiple_of(64) * h.div_ceil(e).next_multiple_of(128); w = (w / 2).max(1); h = (h / 2).max(1) } (t * o.d.max(1) as u64).next_multiple_of(0x10000) }

/// Append a command, with optional out-of-line data whose blob offset goes in a[0].
fn rec(b: u64, op: Op, n: u64, a: &[u64], data: Option<&[u8]>) { st(|s| push(s, b, op, n, a, data)) }
fn push(s: &mut St, b: u64, op: Op, n: u64, a: &[u64], data: Option<&[u8]>) { let c = s.bufs.entry(b).or_default(); let mut v = [0; 9]; v[..a.len()].copy_from_slice(a); if let Some(d) = data { v[0] = c.blob.len() as u64; c.blob.extend_from_slice(d); c.blob.resize(c.blob.len().next_multiple_of(8), 0) } c.rec.push(Cmd { op, n: n as u32, a: v }) }
unsafe fn bytes<'a>(p: u64, n: u64) -> &'a [u8] { if p == 0 || n == 0 { &[] } else { std::slice::from_raw_parts(p as *const u8, n as usize) } }
fn concat(s: &mut St, hs: &[u64], out: &mut Vec<Cmd>, blob: &mut Vec<u8>) { let f = s.frames; for h in hs { match s.lists.get_mut(h) { Some(l) => { l.used = f; let o = blob.len() as u64; out.extend(l.rec.iter().map(|c| { let mut c = *c; if c.op.has_blob() { c.a[0] += o } c })); blob.extend(&l.blob) } None => log!("nvn: unknown command list {h}") } } }
/// Bitfield update on a guest-visible state word.
unsafe fn put(p: u64, wide: bool, at: u64, n: u64, v: u64) { let m = ((1u64 << n) - 1) << at; if wide { let q = p as *mut u64; *q = *q & !m | v << at & m } else { let q = p as *mut u32; *q = *q & !(m as u32) | (v << at & m) as u32 } }

/// Calls made hundreds of times per frame, recognised once by name instead of being compared with every known name on each call.
#[derive(Clone, Copy)] enum Hot { Rec(Op), Stage(Op), Word(Op), Wide(Op), BlendColor, Draw, Handle, Ptr, Get(u8) }
fn hot_id(n: &str) -> Option<Hot> { Some(match n.strip_prefix("nvn")? {
    "CommandBufferBindUniformBuffer" => Hot::Stage(Op::Ubo), "CommandBufferBindStorageBuffer" => Hot::Stage(Op::Ssbo), "CommandBufferBindTexture" => Hot::Stage(Op::Tex),
    "CommandBufferBindBlendState" => Hot::Wide(Op::Blend), "CommandBufferBindDepthStencilState" => Hot::Wide(Op::Depth),
    "CommandBufferBindColorState" => Hot::Word(Op::Color), "CommandBufferBindChannelMaskState" => Hot::Word(Op::Mask), "CommandBufferBindPolygonState" => Hot::Word(Op::Polygon),
    "CommandBufferSetBlendColor" => Hot::BlendColor, "CommandBufferDrawElementsBaseVertex" => Hot::Draw, "DeviceGetTextureHandle" | "DeviceGetTexelFetchHandle" | "DeviceGetImageHandle" => Hot::Handle,
    "CommandBufferBindProgram" => Hot::Rec(Op::Program), "CommandBufferBindVertexBuffer" => Hot::Rec(Op::Vbo),
    "MemoryPoolMap" | "MemoryPoolGetBufferAddress" | "BufferMap" | "BufferGetAddress" | "TextureGetTextureAddress" => Hot::Ptr,
    "TextureGetWidth" => Hot::Get(0), "TextureGetHeight" => Hot::Get(1), "TextureGetDepth" => Hot::Get(2), "TextureGetLevels" => Hot::Get(3), "TextureGetFormat" => Hot::Get(4), "TextureGetTarget" => Hot::Get(5),
    _ => return None }) }
unsafe fn hot(s: &mut St, h: Hot, x: &[u64]) -> u64 {
    const LO: u64 = 0xffff_ffff; let obj = |s: &St| s.t.objs.get(&x[0]).copied().unwrap_or_default();
    match h {
        Hot::Stage(op) => { let g = [0, 2, 1, 3, 4, 5][x[1] as usize % 6]; push(s, x[0], op, 0, &[g, x[2] & LO, x[3], if op == Op::Tex { 0 } else { x[4] }], None) }
        Hot::Rec(op) => push(s, x[0], op, 0, &[if op == Op::Vbo { x[1] & LO } else { x[1] }, x[2], if op == Op::Vbo { x[3] } else { 0 }], None),
        Hot::Wide(op) => push(s, x[0], op, 0, &[*(x[1] as *const u64)], None), Hot::Word(op) => push(s, x[0], op, 0, &[*(x[1] as *const u32) as u64], None),
        Hot::BlendColor => { let p = x[1] as *const u32; push(s, x[0], Op::BlendColor, 0, &[*p as u64, *p.add(1) as u64, *p.add(2) as u64, *p.add(3) as u64], None) }
        Hot::Draw => push(s, x[0], Op::DrawElements, 0, &[x[1] & 15, x[2] & 3, x[3] & LO, x[4], x[5] & LO, 1], None),
        Hot::Handle => return (x[1] & 0xfffff) | (x[2] & 0xfff) << 20, Hot::Ptr => return obj(s).ptr,
        Hot::Get(k) => { let o = obj(s); return [o.w, o.h, o.d, o.levels, o.fmt, o.target][k as usize] as u64 }
    } 0
}

pub unsafe fn dispatch(c: &mut Ctx, to: u64) -> bool {
    let i = (to.wrapping_sub(STUBS) / 16) as usize;
    let Some((name, first, done)) = st(|s| { let n = *s.names.get(i)?; s.calls[i] += 1; let d = s.hot[i].map(|h| hot(s, h, &c.x)); Some((n, s.calls[i] == 1, d)) }) else { return false };
    if let Some(r) = done { c.x[0] = r; return true }
    let x = c.x; let n = name.strip_prefix("nvn").unwrap_or(name);
    let get = |a: u64| st(|s| s.t.objs.get(&a).copied().unwrap_or_default());
    let set = |a: u64, f: &dyn Fn(&mut Obj)| st(|s| f(s.t.objs.entry(a).or_default()));
    let buf = |a: u64, f: &dyn Fn(&mut CmdBuf)| st(|s| f(s.bufs.entry(a).or_default()));
    let vr = c.v; let fl = |i: usize| vr[i] as u32 as u64;
    let mut r = 0u64;
    match n {
        "DeviceGetProcAddress" => { let p = cs(x[1]); r = if p.starts_with("nvn") { stub(&p) } else { 0 } }
        "DeviceGetInteger" => { let v: u32 = match x[1] as u32 { 0 => 53, 1 => 0, 2 => 14, 3 => 65536, 4 => 256, 5 => 8, 6 => 16, 7 => 4, 8 => 16, 9 => 32, 10 => 16, 11 => 4, 12 => 32, 13 => 4, 14 => 16, 15 | 16 => 32, 17 | 18 => 256,
                19 => 4, 20 => 8, 21 | 22 => 4096, 23 | 24 => 1, 25 => 4096, 26 => 131072, 27 => 16, 28..=30 => 1024, 36 => 1024, 37 => 65536, 47 | 49 => 0, 46 | 48 => i32::MAX as u32, n if n >= 40 => 1, _ => 256 };
            *(x[2] as *mut u32) = v; }
        "MemoryPoolBuilderSetStorage" => set(x[0], &|o| { o.ptr = x[1]; o.size = x[2] }), "MemoryPoolBuilderSetFlags" => set(x[0], &|o| o.flags = x[1] as u32),
        "MemoryPoolGetSize" | "BufferGetSize" => r = get(x[0]).size, "MemoryPoolGetFlags" | "BufferBuilderGetFlags" => r = get(x[0]).flags as u64,
        "BufferBuilderSetStorage" | "TextureBuilderSetStorage" => { let p = get(x[1]); set(x[0], &|o| { o.pool = x[1]; o.ptr = p.ptr + x[2]; if n.starts_with('B') { o.size = x[3] } }) }
        "BufferGetMemoryPool" | "TextureGetMemoryPool" => r = get(x[0]).pool, "BufferGetMemoryOffset" | "TextureGetMemoryOffset" => { let o = get(x[0]); r = o.ptr - get(o.pool).ptr }
        "TextureBuilderSetDefaults" | "BufferBuilderSetDefaults" | "MemoryPoolBuilderSetDefaults" | "WindowBuilderSetDefaults" => st(|s| { s.t.objs.insert(x[0], Obj { levels: 1, d: 1, ..Default::default() }); }),
        "TextureBuilderSetSize2D" => set(x[0], &|o| { o.w = x[1] as u32; o.h = x[2] as u32 }), "TextureBuilderSetSize3D" => set(x[0], &|o| { o.w = x[1] as u32; o.h = x[2] as u32; o.d = x[3] as u32 }), "TextureBuilderSetSize1D" => set(x[0], &|o| { o.w = x[1] as u32; o.h = 1 }),
        "TextureBuilderSetWidth" => set(x[0], &|o| o.w = x[1] as u32), "TextureBuilderSetHeight" => set(x[0], &|o| o.h = x[1] as u32), "TextureBuilderSetDepth" => set(x[0], &|o| o.d = x[1] as u32), "TextureBuilderSetLevels" => set(x[0], &|o| o.levels = x[1] as u32),
        "TextureBuilderSetFormat" => set(x[0], &|o| o.fmt = x[1] as u32), "TextureBuilderSetTarget" => set(x[0], &|o| o.target = x[1] as u32),
        "TextureBuilderGetStorageSize" | "TextureGetStorageSize" => r = storage(&get(x[0])), "TextureBuilderGetStorageAlignment" => r = 0x2000, "TextureBuilderGetStorageClass" | "TextureGetStorageClass" => r = 0xfe,
        "WindowBuilderSetTextures" => { set(x[0], &|o| o.n = x[1] as u32); let v = std::slice::from_raw_parts(x[2] as *const u64, x[1] as u32 as usize).to_vec(); st(|s| s.screen = v) }
        "WindowAcquireTexture" => { let k = st(|s| { let f = s.frames; let o = s.t.objs.entry(x[0]).or_default(); f % o.n.max(1) as u64 }); *(x[2] as *mut u32) = k as u32 }
        "QueuePresentTexture" => { let (o, f) = st(|s| (s.screen.get(x[2] as u32 as usize).and_then(|t| s.t.objs.get(t)).copied(), s.frames + 1)); if let Some(o) = o { render::present(o, f) } let wait = st(|s| { s.frames += 1; let now = Instant::now(); if s.frames < uncapped() { s.next = None; return Duration::ZERO } let t = s.next.unwrap_or(now).max(now - Duration::from_millis(250) /* a hitch is caught up, or the game rewinds the music to match the picture */); s.next = Some(t + Duration::from_nanos(16_666_667)); t.saturating_duration_since(now) }); if st(|s| s.frames) == 1 { { log!("nvn: FIRST FRAME presented"); crate::ahead::ready() } } crate::perf::frame(st(|s| s.frames), || std::thread::sleep(wait)) }
        // The game hands the same memory over again only when the lists recorded there are finished with: that is when they are dropped.
        "CommandBufferAddCommandMemory" => { let a = get(x[1]).ptr + x[2]; st(|s| s.lists.retain(|_, l| l.area.1 == 0 || l.area.0 >= a + x[3] || a >= l.area.0 + l.area.1)); buf(x[0], &|o| { o.mem[0] = x[3]; o.mem[1] = 0; o.area = (a, x[3]) }) }
         "CommandBufferAddControlMemory" => buf(x[0], &|o| { o.mem[2] = x[2]; o.mem[3] = 0 }),
        "CommandBufferGetCommandMemorySize" | "CommandBufferGetCommandMemoryFree" => r = st(|s| s.bufs.entry(x[0]).or_default().mem[0]), "CommandBufferGetControlMemorySize" | "CommandBufferGetControlMemoryFree" => r = st(|s| s.bufs.entry(x[0]).or_default().mem[2]),
        "CommandBufferSetMemoryCallback" => buf(x[0], &|o| o.cb = x[1]), "CommandBufferSetMemoryCallbackData" => buf(x[0], &|o| o.cbd = x[1]),
        "CommandBufferBeginRecording" => { let o = st(|s| { let o = s.bufs.entry(x[0]).or_default(); o.rec.clear(); o.blob.clear(); (o.mem, o.cb, o.cbd) }); for (k, cap) in [(0, o.0[0]), (1, o.0[2])] { if cap == 0 && o.1 != 0 { c.x[0] = x[0]; c.x[1] = k; c.x[2] = 0x1000; c.x[3] = o.2; call(c, o.1) } } }
        "CommandBufferEndRecording" => r = st(|s| { s.handles += 1; let o = s.bufs.entry(x[0]).or_default(); let l = List { rec: std::mem::take(&mut o.rec), blob: std::mem::take(&mut o.blob), used: s.frames, area: o.area }; s.lists.insert(s.handles, l); s.order.push_back(s.handles); let f = s.frames; sweep(&mut s.lists, &mut s.order, f); s.handles }),
        "CommandBufferCallCommands" => { let hs: Vec<u64> = std::slice::from_raw_parts(x[2] as *const u64, x[1] as u32 as usize).to_vec(); st(|s| { let mut b = s.bufs.remove(&x[0]).unwrap_or_default(); concat(s, &hs, &mut b.rec, &mut b.blob); s.bufs.insert(x[0], b); }) }
        "QueueSubmitCommands" => { let hs = std::slice::from_raw_parts(x[2] as *const u64, x[1] as u32 as usize).to_vec(); let (mut a, mut b) = (vec![], vec![]); st(|s| concat(s, &hs, &mut a, &mut b)); render::submit(a, b) }
        "CommandBufferBindVertexBuffers" => for i in 0..x[2] as u32 as u64 { let p = (x[3] + 16 * i) as *const u64; rec(x[0], Op::Vbo, 0, &[(x[1] + i) & 0xffff_ffff, *p, *p.add(1)], None) },
        "CommandBufferBindVertexAttribState" => rec(x[0], Op::Attribs, x[1], &[], Some(bytes(x[2], (x[1] as u32 as u64) * 4))),
        "CommandBufferBindVertexStreamState" => rec(x[0], Op::Streams, x[1], &[], Some(bytes(x[2], (x[1] as u32 as u64) * 8))),
        "CommandBufferSetRenderTargets" => { let n = x[1] as u32 as u64; let mut v = bytes(x[2], n * 8).to_vec(); v.extend(x[4].to_le_bytes()); rec(x[0], Op::Targets, n + 1, &[], Some(&v)) }
        "CommandBufferSetViewports" | "CommandBufferSetScissors" => rec(x[0], if n.ends_with("Viewports") { Op::Viewports } else { Op::Scissors }, x[2] * 4, &[0, x[1] & 0xffff_ffff], Some(bytes(x[3], x[2] as u32 as u64 * 16))),
        "CommandBufferSetViewport" => { let v: Vec<u8> = (1..5).flat_map(|i| (x[i] as i32 as f32).to_le_bytes()).collect(); rec(x[0], Op::Viewports, 4, &[], Some(&v)) }
        "CommandBufferSetScissor" => { let v: Vec<u8> = (1..5).flat_map(|i| (x[i] as u32).to_le_bytes()).collect(); rec(x[0], Op::Scissors, 4, &[], Some(&v)) }
        "CommandBufferSetDepthRange" => rec(x[0], Op::DepthRange, 0, &[fl(0), fl(1)], None),
        "CommandBufferSetPolygonOffsetClamp" => rec(x[0], Op::PolyOffset, 0, &[fl(0), fl(1)], None),
        "CommandBufferSetStencilRef" | "CommandBufferSetStencilMask" | "CommandBufferSetStencilValueMask" => rec(x[0], match n { "CommandBufferSetStencilRef" => Op::StencilRef, "CommandBufferSetStencilMask" => Op::StencilMask, _ => Op::StencilValueMask }, 0, &[x[1] & 3, x[2] & 255], None),
        "CommandBufferClearTexture" => { let p = x[4] as *const u32; rec(x[0], Op::ClearColor, 0, &[x[1], *p as u64, *p.add(1) as u64, *p.add(2) as u64, *p.add(3) as u64], None) }
        "CommandBufferClearColor" => { let p = x[2] as *const u32; rec(x[0], Op::ClearTarget, 0, &[x[1] & 7, *p as u64, *p.add(1) as u64, *p.add(2) as u64, *p.add(3) as u64, x[3] & 15], None) }
        "CommandBufferClearDepthStencil" => rec(x[0], Op::ClearDepth, 0, &[fl(0), x[1] & 1, x[2] & 255, x[3] & 255], None),
        "CommandBufferDrawArrays" => rec(x[0], Op::DrawArrays, 0, &[x[1] & 15, x[2] & 0xffff_ffff, x[3] & 0xffff_ffff, 0, 0, 1], None),
        "CommandBufferDrawElements" => rec(x[0], Op::DrawElements, 0, &[x[1] & 15, x[2] & 3, x[3] & 0xffff_ffff, x[4], 0, 1], None),
        "CommandBufferDrawElementsInstanced" => rec(x[0], Op::DrawElements, 0, &[x[1] & 15, x[2] & 3, x[3] & 0xffff_ffff, x[4], x[5] & 0xffff_ffff, x[7] & 0xffff_ffff, x[6] & 0xffff_ffff], None),
        "CommandBufferDrawArraysInstanced" => rec(x[0], Op::DrawArrays, 0, &[x[1] & 15, x[2] & 0xffff_ffff, x[3] & 0xffff_ffff, 0, 0, x[5] & 0xffff_ffff, x[4] & 0xffff_ffff], None),
        "CommandBufferSetCopyRowStride" => rec(x[0], Op::CopyStride, 0, &[x[1]], None),
        "CommandBufferCopyBufferToTexture" => { let g = x[4] as *const u32; let v = |i| *g.add(i) as u64; rec(x[0], Op::CopyBufTex, 0, &[x[1], x[2], v(0), v(1), v(3), v(4), x[5] & 0xffff_ffff], None) }
        "CommandBufferCopyTextureToTexture" => { let (a, b) = (x[3] as *const u32, x[6] as *const u32); let v = |p: *const u32, i| *p.add(i) as u64; rec(x[0], Op::CopyTexTex, 0, &[x[1], x[4], v(a, 0), v(a, 1), v(b, 0), v(b, 1), v(a, 3), v(a, 4) | x[7] << 32, v(b, 3) << 32 | v(b, 4)], None); { static SEEN: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(vec![]); let f = x[7] as u32; let mut g = SEEN.lock().unwrap(); if !g.contains(&f) { g.push(f); log!("nvn: texture copy with options {f:#x}, {}x{}", v(a, 3), v(a, 4)) } } }
        "BlendStateSetDefaults" => *(x[0] as *mut u64) = u64::from_le_bytes([0, 2, 1, 2, 1, 1, 1, 0]), "BlendStateSetBlendTarget" => put(x[0], true, 0, 8, x[1]),
        "BlendStateSetBlendFunc" => for i in 1..5 { put(x[0], true, 8 * i, 8, x[i as usize]) }, "BlendStateSetBlendEquation" => for i in 1..3 { put(x[0], true, 32 + 8 * i, 8, x[i as usize]) },
        "ColorStateSetDefaults" => *(x[0] as *mut u32) = 0, "ColorStateSetBlendEnable" => put(x[0], false, x[1] & 7, 1, x[2] & 1), "ColorStateSetLogicOp" | "ColorStateSetAlphaTest" => if first { log!("nvn: {n}({}) has no effect", x[1] as u32) },
        "ChannelMaskStateSetDefaults" => *(x[0] as *mut u32) = !0, "ChannelMaskStateSetChannelMask" => for i in 0..4 { put(x[0], false, (x[1] & 7) * 4 + i, 1, x[2 + i as usize] & 1) },
        "PolygonStateSetDefaults" => *(x[0] as *mut u32) = 0b10100, "PolygonStateSetCullFace" => put(x[0], false, 0, 2, x[1]), "PolygonStateSetFrontFace" => put(x[0], false, 2, 1, x[1]), "PolygonStateSetPolygonMode" => put(x[0], false, 3, 2, x[1]),
        "DepthStencilStateSetDefaults" => *(x[0] as *mut u64) = 0x0111_0111_0808_0202, "DepthStencilStateSetDepthTestEnable" => put(x[0], true, 0, 1, x[1] & 1), "DepthStencilStateSetDepthWriteEnable" => put(x[0], true, 1, 1, x[1] & 1), "DepthStencilStateSetStencilTestEnable" => put(x[0], true, 2, 1, x[1] & 1), "DepthStencilStateSetDepthFunc" => put(x[0], true, 8, 4, x[1]),
        "DepthStencilStateSetStencilFunc" => for k in 0..2 { if x[1] >> k & 1 != 0 { put(x[0], true, 16 + 8 * k, 4, x[2]) } }, "DepthStencilStateSetStencilOp" => for k in 0..2 { if x[1] >> k & 1 != 0 { for i in 0..3 { put(x[0], true, 32 + 16 * k + 4 * i, 4, x[2 + i as usize]) } } },
        "VertexAttribStateSetDefaults" => *(x[0] as *mut u32) = 0, "VertexAttribStateSetFormat" => { put(x[0], false, 0, 8, x[1]); put(x[0], false, 8, 14, x[2]) } "VertexAttribStateSetStreamIndex" => put(x[0], false, 22, 4, x[1]),
        "VertexStreamStateSetDefaults" => *(x[0] as *mut u64) = 0, "VertexStreamStateSetStride" => put(x[0], true, 0, 32, x[1]), "VertexStreamStateSetDivisor" => put(x[0], true, 32, 31, x[1]),
        "TextureBuilderSetStride" => set(x[0], &|o| o.stride = x[1] as u32), "TextureBuilderSetPackagedTextureLayout" => { let v = *(x[1] as *const u32); set(x[0], &|o| { o.block = v & 7; o.pad = 1 }) }
        "TextureBuilderSetSwizzle" | "TextureViewSetSwizzle" => set(x[0], &|o| o.swz = (x[1] & 15 | (x[2] & 15) << 4 | (x[3] & 15) << 8 | (x[4] & 15) << 12) as u32),
        "TextureViewSetDefaults" => st(|s| { s.t.objs.insert(x[0], Obj::default()); }), "TextureViewSetFormat" => set(x[0], &|o| o.fmt = x[1] as u32),
        "TexturePoolRegisterTexture" => { let (mut o, v) = (get(x[2]), get(x[3])); let mut w = if o.swz != 0 { o.swz } else { 0x5432 }; if x[3] != 0 { if v.fmt != 0 { o.fmt = v.fmt } if v.swz != 0 { w = v.swz } } st(|s| { s.t.texs.insert(x[1] as u32, (o, w)); }) }
        "SamplerBuilderSetDefaults" => st(|s| { s.t.objs.insert(x[0], Obj::default()); }), "SamplerBuilderSetMinMagFilter" => set(x[0], &|o| { o.samp[0] = x[1] as u32; o.samp[1] = x[2] as u32 }), "SamplerBuilderSetWrapMode" => set(x[0], &|o| for i in 0..3 { o.samp[2 + i] = x[1 + i] as u32 }),
        "SamplerPoolRegisterSampler" => { let o = get(x[2]); st(|s| { s.t.samps.insert(x[1] as u32, o); }) }
        "DeviceSetWindowOriginMode" => { log!("nvn: window origin {}", x[1] as u32); render::ORIGIN.store(x[1] as u32, SeqCst) } "DeviceSetDepthMode" => { log!("nvn: depth mode {}", x[1] as u32); render::DEPTH.store(x[1] as u32, SeqCst) }
        "ProgramSetShaders" | "ProgramSetShadersExt" => { let p = x[2] as *const u64; if first { log!("nvn: {n} n={} {:x?}", x[1], std::slice::from_raw_parts(p, 12)) } let step = if n.ends_with("Ext") { 3 } else { 2 }; let g = st(|s| { s.gen += 1; s.gen }); set(x[0], &|o| { o.gen = g; o.sh = Default::default(); for i in 0..(x[1] as usize).min(3) { o.sh[i] = [*p.add(i * step), *p.add(i * step + 1)] } }); render::prepare((x[0], g), get(x[0]).sh); r = 1 }
        "CommandBufferReportCounter" => { *(x[2] as *mut [u64; 2]) = [0, crate::kernel::ticks() * 32] }
        "SyncWait" | "QueueGetError" | "QueueWaitSync" | "DeviceGetDebugLabel" => {}
        _ if n.ends_with("Initialize") => { let mut b = get(x[1]); st(|s| { s.gen += 1; b.gen = s.gen; s.t.objs.insert(x[0], b); }); r = 1 }
        _ if n.starts_with("CommandBufferSet") || n.starts_with("CommandBufferBind") || n.starts_with("CommandBufferBarrier") => {}
        _ if n.starts_with("CommandBuffer") && first => log!("nvn: command {n} ignored"),
        _ if n.contains("Get") && first => log!("nvn: {n}({:#x}, {:#x}) devolveu 0 <- {}", x[1], x[2], place(x[30])),
        _ => {}
    }
    c.x = x; c.x[0] = r; true
}

pub fn with_tables<R>(f: impl FnOnce(&Tables) -> R) -> R { st(|s| f(&s.t)) }
/// Forgets old command lists a few at a time: dropping thousands at once froze the game for 60-100 ms, and it then rewound the music.
fn sweep(lists: &mut Map<u64, List>, order: &mut std::collections::VecDeque<u64>, frame: u64) {
    while order.front().is_some_and(|h| !lists.contains_key(h)) { order.pop_front(); }
    for _ in 0..4 { if lists.len() <= 4096 { return } let Some(h) = order.pop_front() else { return }; if lists.get(&h).is_some_and(|l| l.used + 600 > frame) { order.push_back(h) } else { lists.remove(&h); } }
}
/// GC_UNCAP=N: no pacing before frame N, to get through the menus faster in tests.
fn uncapped() -> u64 { static U: std::sync::OnceLock<u64> = std::sync::OnceLock::new(); *U.get_or_init(|| std::env::var("GC_UNCAP").ok().and_then(|v| v.parse().ok()).unwrap_or(0)) }
pub fn frames() -> u64 { st(|s| s.frames) }
pub fn screen() -> Option<Obj> { st(|s| s.t.objs.get(&s.screen[(s.frames % s.screen.len().max(1) as u64) as usize]).copied()) }

#[cfg(test)] mod tests {
    use super::*;
    #[test] fn sweep_is_gradual_and_keeps_used_lists() {
        let l = |used| List { rec: vec![], blob: vec![], used, area: (0, 0) }; let mut m: Map<u64, List> = (0..5000).map(|h| (h, l(if h < 2 { 1000 } else { 0 }))).collect(); let mut o = (0..5000).collect();
        sweep(&mut m, &mut o, 1000); assert_eq!(m.len(), 4998); assert!(m.contains_key(&0) && m.contains_key(&1) && !m.contains_key(&2));
        for _ in 0..1000 { sweep(&mut m, &mut o, 1000) } assert_eq!((m.len(), o.len()), (4096, 4096)) }
}
