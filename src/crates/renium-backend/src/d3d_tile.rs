//! D3D11.2 sparse tiled backing and idle compaction for large RGBA16F render targets.
use crate::d3d::{Guid, HRESULT, Raw, by_processor, original, query, release, shadow_inner, slot};
use crate::speed::Speed;
use crate::trace::line;
use core::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, RwLock};
use std::time::{Duration, Instant};

const fn guid(a: u32, b: u16, c: u16, d: u64) -> Guid {
    Guid(a, b, c, d.to_be_bytes())
}
const D2: Guid = guid(0x9d06dffa, 0xd1e5, 0x4d07, 0x83a81bb123f2f841);
const C2: Guid = guid(0x420d5b32, 0xb90c, 0x4da4, 0xbef0359f6a24a83a);
const DN: Guid = guid(0xa06eb39a, 0x50da, 0x425b, 0x8c314eecd6c270f3);
const TILE: usize = 65_536;

macro_rules! com {
    ($fp:expr, ($($t:ty),*) -> $r:ty, $($a:expr),*) => {
        std::mem::transmute::<usize, unsafe extern "system" fn($($t),*) -> $r>($fp)($($a),*)
    };
}

mod atlas;

type Ranges = [Vec<u32>; 3]; // [flags, offsets, counts]
type Scan = ([u8; 8], Vec<(u32, u32)>, (u32, u32));

struct Tex {
    res: usize,
    dim: [u32; 7], // w, h, tw, th, wt, ht, total
    pool: usize,
    active: Vec<(u32, u32)>,
    clear: Option<[f32; 4]>, // Some => compacted; None + pool!=0 => full; pool==0 => null
    warm: (u8, u64),         // (staged-expand step, last present frame)
}

static D3D: RwLock<Option<[usize; 4]>> = RwLock::new(None); // [dev, dev2, ctx, ctx2]
static TEXS: Mutex<Vec<Tex>> = Mutex::new(Vec::new());
/// Destroyed textures `texs` has yet to forget. D3D11 destroys released objects inside later
/// calls of any kind, such as the ones made here with `TEXS` locked, so `drop_tex` must not
/// lock `TEXS`, and no D3D11 call may be made with this locked.
static DEAD: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static FRAME: AtomicU64 = AtomicU64::new(0);

pub(crate) fn note_present() {
    FRAME.fetch_add(1, Relaxed);
}

fn px_to_f32(px: [u8; 8]) -> Option<[f32; 4]> {
    let mut out = [0.0f32; 4];
    for (i, dst) in out.iter_mut().enumerate() {
        let b = u16::from_le_bytes([px[i * 2], px[i * 2 + 1]]);
        let (s, e, m) = (
            u32::from(b >> 15) << 31,
            u32::from((b >> 10) & 31),
            u32::from(b & 1023),
        );
        *dst = match e {
            0 if m == 0 => f32::from_bits(s),
            0 => f32::from_bits(s | (m as f32 * f32::from_bits(0x3380_0000)).to_bits()),
            31 if m == 0 => f32::from_bits(s | 0x7f80_0000),
            31 => return None,
            _ => f32::from_bits(s | ((e + 112) << 23) | (m << 13)),
        };
    }
    Some(out)
}

unsafe extern "system" fn drop_tex(data: *mut c_void) {
    if let Ok(mut dead) = DEAD.lock() {
        dead.push(data as usize);
    }
}

/// The tracked textures without the destroyed ones, whose addresses new textures can have.
fn texs() -> Option<MutexGuard<'static, Vec<Tex>>> {
    let mut g = TEXS.lock().ok()?;
    loop {
        let next = DEAD.lock().ok()?.pop();
        let Some(res) = next else { return Some(g) };
        if let Some(i) = g.iter().position(|t| t.res == res)
            && let p = g.swap_remove(i).pool
            && p != 0
        {
            unsafe { release(p as Raw) };
        }
    }
}

/// Mesa's drawing with the processor answers for a timer on the thread that asks, with the very
/// things its own thread is drawing with. So the answer sometimes never comes, or the engine ends
/// without a word. It gets no timer: not the engine's own six, nor the thousands of the profiler,
/// which the engine itself leaves out on Intel's cards.
///
/// D3D11_QUERY_SO_OVERFLOW_PREDICATE_STREAM3, which nothing uses, stands for them.
const NO_TIMER: u32 = 15;

unsafe fn query_type(query: Raw) -> u32 {
    let mut desc = [0u32; 2];
    unsafe { com!(slot(query, 8), (Raw, *mut [u32; 2]) -> (), query, &mut desc) };
    desc[0]
}

unsafe extern "system" fn create_query(dev: Raw, desc: *const [u32; 2], out: *mut Raw) -> HRESULT {
    let mut desc = unsafe { *desc };
    // D3D11_QUERY_TIMESTAMP and D3D11_QUERY_TIMESTAMP_DISJOINT.
    if matches!(desc[0], 2 | 3) {
        desc[0] = NO_TIMER;
    }
    unsafe { com!(original(dev, 24), (Raw, *const [u32; 2], *mut Raw) -> HRESULT, dev, &desc, out) }
}

/// `Begin` and `End`.
unsafe extern "system" fn unless_timer<const AT: usize>(ctx: Raw, query: Raw) {
    unsafe {
        if query_type(query) != NO_TIMER {
            com!(original(ctx, AT), (Raw, Raw) -> (), ctx, query);
        }
    }
}

/// The profiler's questions for its timers: one that was answered "not yet" since then, and whether
/// the wait for it was given up.
static ASKED: Mutex<Option<(usize, Instant, bool)>> = Mutex::new(None);

/// `GetData`. The engine's profiler asks each frame for the timers of an earlier one, again and
/// again until it has the time, and froze for good on one that never came, also with a graphics
/// card. After a second it is told that there is none, and so for the others until one is there.
unsafe extern "system" fn get_data(
    ctx: Raw,
    query: Raw,
    data: Raw,
    size: u32,
    flags: u32,
) -> HRESULT {
    const S_FALSE: HRESULT = 1;
    const D3D11_QUERY_EVENT: u32 = 0;
    const DXGI_ERROR_INVALID_CALL: HRESULT = 0x887a_0001_u32 as HRESULT;
    if size != 0 && unsafe { query_type(query) } == NO_TIMER {
        // The engine goes on without its own when they are not there yet, the profiler would wait.
        return if flags == 0 {
            DXGI_ERROR_INVALID_CALL
        } else {
            S_FALSE
        };
    }
    let poll = || unsafe {
        com!(original(ctx, 29), (Raw, Raw, Raw, u32, u32) -> HRESULT, ctx, query, data, size, flags)
    };
    let mut hr = poll();
    // Studio stops polling the previous frame after two seconds and then reuses
    // instance buffers the device may still need for the color pass. Finish
    // that wait here, giving the processors time to draw on a software device.
    if size == 0
        && flags == 0
        && crate::headless::on()
        && unsafe { query_type(query) } == D3D11_QUERY_EVENT
    {
        while hr == S_FALSE {
            if LEAVES_OUT.load(Relaxed) {
                std::thread::sleep(Duration::from_millis(1));
            } else {
                std::thread::yield_now();
            }
            hr = poll();
        }
    }
    // Nothing else of the engine asks for eight bytes and may be made to wait.
    if size != 8 || flags != 0 {
        return hr;
    }
    let mut asked = ASKED.lock().unwrap();
    match &mut *asked {
        _ if hr != S_FALSE => *asked = None,
        Some((_, _, true)) => return DXGI_ERROR_INVALID_CALL,
        Some((of, since, given_up)) if *of == query as usize => {
            if since.elapsed() > Duration::from_secs(1) {
                *given_up = true;
                line(format_args!("d3d: a timer of the profiler never came"));
            }
        }
        _ => *asked = Some((query as usize, Instant::now(), false)),
    }
    hr
}

/// What Studio writes for a device that is gone, until it unmaps it: the resource, its part and the memory.
struct Nowhere(usize, u32, *mut u8, std::alloc::Layout);
// SAFETY: plain memory, and only who holds the list frees it.
unsafe impl Send for Nowhere {}
impl Drop for Nowhere {
    fn drop(&mut self) {
        // SAFETY: made in `map` with the same layout.
        unsafe { std::alloc::dealloc(self.2, self.3) };
    }
}
static NOWHERE: Mutex<Vec<Nowhere>> = Mutex::new(Vec::new());
static NOWHERES: AtomicU64 = AtomicU64::new(0);

/// `D3D11_MAPPED_SUBRESOURCE`.
#[repr(C)]
struct Mapped(*mut u8, u32, u32);

/// `Map`. A device that is gone maps nothing, and Studio writes to the address it did not get. What
/// it writes then goes nowhere, until it draws with another device.
unsafe extern "system" fn map(
    ctx: Raw,
    res: Raw,
    part: u32,
    how: u32,
    flags: u32,
    out: *mut Mapped,
) -> HRESULT {
    let hr = unsafe {
        com!(original(ctx, 14), (Raw, Raw, u32, u32, u32, *mut Mapped) -> HRESULT, ctx, res, part, how, flags, out)
    };
    // DXGI_ERROR_DEVICE_REMOVED, _HUNG, _RESET and _DRIVER_INTERNAL_ERROR. D3D11_MAP_READ is 1.
    let gone = matches!(
        hr as u32,
        0x887a_0005 | 0x887a_0006 | 0x887a_0007 | 0x887a_0020
    );
    if !gone || how == 1 || out.is_null() {
        return hr;
    }
    let (row, slice, bytes) = unsafe { extent(res, part) };
    let Ok(layout) = std::alloc::Layout::from_size_align(bytes.max(1), 256) else {
        return hr;
    };
    let memory = unsafe { std::alloc::alloc_zeroed(layout) };
    if memory.is_null() {
        return hr;
    }
    let mut list = NOWHERE.lock().unwrap();
    list.push(Nowhere(res as usize, part, memory, layout));
    NOWHERES.store(list.len() as u64, Relaxed);
    unsafe { *out = Mapped(memory, row, slice) };
    0
}

/// `Unmap`.
unsafe extern "system" fn unmap(ctx: Raw, res: Raw, part: u32) {
    if NOWHERES.load(Relaxed) != 0 {
        let mut list = NOWHERE.lock().unwrap();
        if let Some(i) = list.iter().position(|n| (n.0, n.1) == (res as usize, part)) {
            list.swap_remove(i);
            NOWHERES.store(list.len() as u64, Relaxed);
            return;
        }
    }
    unsafe { com!(original(ctx, 15), (Raw, Raw, u32) -> (), ctx, res, part) }
}

pub(crate) fn map_hooks() -> [(usize, usize); 2] {
    [
        (14, map as *const () as usize),
        (15, unmap as *const () as usize),
    ]
}

/// The bytes of a row, of a slice and of all of one part of a resource. No format has more than 16
/// bytes for a pixel.
unsafe fn extent(res: Raw, part: u32) -> (u32, u32, usize) {
    let (mut kind, mut d) = (0u32, [0u32; 11]);
    // ID3D11Resource::GetType is slot 7, GetDesc of each kind 10. A buffer's starts with its bytes.
    unsafe {
        com!(slot(res, 7), (Raw, *mut u32) -> (), res, &mut kind);
        com!(slot(res, 10), (Raw, *mut u32) -> (), res, d.as_mut_ptr());
    }
    if kind == 1 {
        return (d[0], d[0], d[0] as usize);
    }
    // Width, then height and depth for those that have them, then the number of mip levels.
    let sides = kind.clamp(2, 4) as usize - 1;
    let mip = part % d[sides].max(1);
    let side = |i: usize| if i < sides { (d[i] >> mip).max(1) } else { 1 };
    let row = side(0).saturating_mul(16);
    let slice = row.saturating_mul(side(1));
    (row, slice, slice as usize * side(2) as usize)
}

/// Whether the processor draws for headless, which then leaves out what nobody will see: while a
/// picture still waits for something, what goes into a target of the picture's `UNSEEN` size, or of
/// a half, a quarter or an eighth of it, where light and glow are made for each frame. Shadows,
/// reflections and clothes stay from frame to frame and have sizes of their own.
pub static LEAVES_OUT: AtomicBool = AtomicBool::new(false);
pub static UNSEEN: AtomicU64 = AtomicU64::new(0);
/// Whether the engine draws into such a target now.
static LEFT_OUT: AtomicBool = AtomicBool::new(false);

unsafe fn note_target(n: u32, targets: *const Raw, depth: Raw) {
    let size = UNSEEN.load(Relaxed);
    let mut desc = [0u32; 11];
    unsafe {
        let view = if n != 0 && !targets.is_null() && !(*targets).is_null() {
            *targets
        } else {
            depth
        };
        if size != 0 && !view.is_null() {
            let (mut texture, mut kind) = (std::ptr::null_mut(), 0);
            com!(slot(view, 7), (Raw, *mut Raw) -> (), view, &mut texture);
            com!(slot(texture, 7), (Raw, *mut u32) -> (), texture, &mut kind);
            // D3D11_RESOURCE_DIMENSION_TEXTURE2D
            if kind == 3 {
                com!(slot(texture, 10), (Raw, *mut [u32; 11]) -> (), texture, &mut desc);
            }
            release(texture);
        }
    }
    let [w, h] = [(size >> 32) as u32, size as u32];
    let unseen = (0..4).any(|part| [w >> part, h >> part] == desc[..2]);
    LEFT_OUT.store(size != 0 && unseen, Relaxed);
}

unsafe extern "system" fn target(ctx: Raw, n: u32, r: *const Raw, d: Raw) {
    unsafe {
        let mut views = [std::ptr::null_mut(); 8];
        let r = atlas::target(ctx, n, r, d, &mut views);
        note_target(n, r, d);
        com!(original(ctx, 33), (Raw, u32, *const Raw, Raw) -> (), ctx, n, r, d)
    }
}

#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn target_uav(
    ctx: Raw,
    n: u32,
    r: *const Raw,
    d: Raw,
    first: u32,
    uavs: u32,
    u: *const Raw,
    counts: *const u32,
) {
    unsafe {
        let mut views = [std::ptr::null_mut(); 8];
        let r = atlas::target(ctx, n, r, d, &mut views);
        note_target(n, r, d);
        com!(original(ctx, 34), (Raw, u32, *const Raw, Raw, u32, u32, *const Raw, *const u32) -> (), ctx, n, r, d, first, uavs, u, counts)
    }
}

// DrawAuto takes no arguments and the indirect draws take a buffer pointer.
macro_rules! draw {
    ($at:literal $(, $arg:ident: $ty:ty)*) => {{
        unsafe extern "system" fn issue(c: Raw $(, $arg: $ty)*) {
            if !LEFT_OUT.load(Relaxed) || UNSEEN.load(Relaxed) == 0 {
                unsafe {
                    atlas::draw(c);
                    com!(original(c, $at), (Raw $(, $ty)*) -> (), c $(, $arg)*)
                }
            }
        }
        ($at, issue as *const () as usize)
    }};
}

/// Hook the engine's D3D11 device and immediate context, for tiles when Tier 2+ tiled resources
/// exist.
///
/// # Safety
/// `dev` and `ctx` are live `ID3D11Device` and `ID3D11DeviceContext` COM pointers.
pub unsafe fn attach(dev: Raw, ctx: Raw) {
    if dev.is_null() || ctx.is_null() {
        return;
    }
    let mut dh = Vec::new();
    let mut ch = Vec::new();
    if Speed::LazyShaders.on() && crate::d3d_shader::init(dev) {
        dh.extend_from_slice(&crate::d3d_shader::dev_hooks());
        ch.extend_from_slice(&crate::d3d_shader::ctx_hooks());
    }
    ch.push((29, get_data as *const () as usize));
    ch.extend_from_slice(&map_hooks());
    let processor = unsafe { by_processor(dev) };
    LEAVES_OUT.store(processor && crate::headless::on(), Relaxed);
    if LEAVES_OUT.load(Relaxed) {
        if crate::headless::no_shell() {
            static UPLOAD: std::sync::Once = std::sync::Once::new();
            UPLOAD.call_once(crate::headless::direct_uploads);
            if Speed::ShadowAtlas.on() {
                dh.push((5, picture_texture::<true> as *const () as usize));
                dh.push((7, atlas::view::<7> as *const () as usize));
                dh.push((9, atlas::view::<9> as *const () as usize));
                ch.extend_from_slice(&[
                    // SetShaderResources for PS, VS, GS, HS, DS and CS.
                    (8, atlas::sample::<8> as *const () as usize),
                    (25, atlas::sample::<25> as *const () as usize),
                    (31, atlas::sample::<31> as *const () as usize),
                    (59, atlas::sample::<59> as *const () as usize),
                    (63, atlas::sample::<63> as *const () as usize),
                    (67, atlas::sample::<67> as *const () as usize),
                    draw!(38),
                    draw!(39, buffer: Raw, offset: u32),
                    draw!(40, buffer: Raw, offset: u32),
                    (50, atlas::clear as *const () as usize),
                ]);
            } else {
                dh.push((5, picture_texture::<false> as *const () as usize));
            }
        }
        ch.extend_from_slice(&[
            draw!(12, indices: u32, start: u32, base: i32),
            draw!(13, vertices: u32, start: u32),
            draw!(20, indices: u32, count: u32, start: u32, base: i32, first: u32),
            draw!(21, vertices: u32, count: u32, start: u32, first: u32),
            (33, target as *const () as usize),
            (34, target_uav as *const () as usize),
        ]);
    }
    if processor {
        line(format_args!("d3d: the processor draws, without timers"));
        dh.push((24, create_query as *const () as usize));
        ch.push((27, unless_timer::<27> as *const () as usize));
        ch.push((28, unless_timer::<28> as *const () as usize));
    }
    let mut opts = [0u32; 4];
    let p = opts.as_mut_ptr().cast();
    let hr =
        unsafe { com!(slot(dev, 33), (Raw, u32, *mut c_void, u32) -> HRESULT, dev, 10, p, 16) };
    // Tiles keep the device until there is another; headless lets it go again.
    if crate::trace::env("RENIUM_TILES").is_some()
        // Only for a trial on a Windows PC that may crash, and never under Wine, whichever: DXVK hands the tiles
        // to the driver of the system. NVIDIA's for Linux (580.105.08) very likely took the whole computer down
        // when they were given back, on 25 Dec 2026.
        && crate::window::wine().is_none()
        && !crate::headless::on()
        && (*D3D.read().unwrap()).is_none_or(|d| unsafe { crate::d3d::lost(d[0] as Raw) })
        && hr >= 0
        && opts[0] >= 2
        && let Some(d2) = (unsafe { query(dev, &D2) })
    {
        if let Some(c2) = unsafe { query(ctx, &C2) } {
            let ids = [dev as usize, d2 as usize, ctx as usize, c2 as usize];
            let old = D3D.write().unwrap().replace(ids);
            if let Some([_, d2, _, c2]) = old {
                let pools = texs().map(|mut g| std::mem::take(&mut *g));
                let pools = pools.into_iter().flatten().map(|t| t.pool);
                pools
                    .chain([d2, c2])
                    .for_each(|p| unsafe { release(p as Raw) });
            }
            dh.push((5, dev_create_tex2d as *const () as usize));
            ch.extend_from_slice(&[
                (33, ctx_om_rtv as *const () as usize),
                (34, ctx_om_rtv_uav as *const () as usize),
                (50, ctx_clear_rtv as *const () as usize),
            ]);
            line(format_args!(
                "d3d_tile: attached (TiledResourcesTier={})",
                opts[0]
            ));
        } else {
            unsafe { release(d2) };
        }
    }
    if unsafe { shadow_inner(ctx, 115, &ch, false) } != 0 && !dh.is_empty() {
        unsafe { shadow_inner(dev, 43, &dh, false) };
    }
}

unsafe fn create_buf(dev: Raw, bytes: u32, misc: u32) -> Option<Raw> {
    let (desc, mut out) = ([bytes, 0, 0, 0, misc, 0], std::ptr::null_mut());
    let hr = unsafe {
        com!(slot(dev, 3), (Raw, *const u32, *const c_void, *mut Raw) -> HRESULT, dev, desc.as_ptr(), std::ptr::null(), &mut out)
    };
    (hr >= 0 && !out.is_null()).then_some(out)
}

unsafe fn map_tiles(ctx2: Raw, res: Raw, total: u32, pool: Raw, r: [&[u32]; 3]) -> bool {
    let n = r[0].len() as u32;
    unsafe {
        com!(slot(ctx2, 134), (Raw, Raw, u32, *const [u32; 4], *const [u32; 4], Raw, u32, *const u32, *const u32, *const u32, u32) -> HRESULT, ctx2, res, 1, &[0; 4], &[total, 0, 0, 0], pool, n, r[0].as_ptr(), r[1].as_ptr(), r[2].as_ptr(), 0)
            >= 0
    }
}

unsafe fn barrier(ctx2: Raw, res: Raw) {
    unsafe { com!(slot(ctx2, 139), (Raw, Raw, Raw) -> (), ctx2, std::ptr::null_mut(), res) };
}

unsafe fn copy_tiles(ctx2: Raw, res: Raw, active: &[(u32, u32)], buf: Raw, flags: u32) {
    for (i, &(x, y)) in active.iter().enumerate() {
        unsafe {
            com!(slot(ctx2, 136), (Raw, Raw, *const [u32; 4], *const [u32; 4], Raw, u64, u32) -> (), ctx2, res, &[x, y, 0, 0], &[1, 0, 0, 0], buf, (i * TILE) as u64, flags)
        };
    }
}

/// Active tiles live in `pool[0..active.len()]`; constant tiles share `pool[active.len()]` when
/// compacted and expand into `pool[active.len()..total]` via a NULL-masked ClearRTV pass.
fn encode_ranges(wt: u32, ht: u32, active: &[(u32, u32)], expand: bool) -> (Ranges, Ranges) {
    let (total, mut ai, mut lin, mut free) = ((wt * ht) as usize, 0, 0, active.len() as u32);
    let (mut a, mut b) = (Ranges::default(), Ranges::default());
    let add = |r: &mut Ranges, v: [u32; 3]| (0..3).for_each(|i| r[i].push(v[i]));
    while lin < total {
        let next = active
            .get(ai)
            .map_or(total, |&(x, y)| (y * wt + x) as usize);
        if lin < next {
            let n = (next - lin) as u32;
            if expand {
                add(&mut a, [0, free, n]);
                add(&mut b, [2, 0, n]);
                free += n;
            } else {
                add(&mut a, [4, active.len() as u32, n]);
            }
            lin = next;
        } else {
            let (start, mut n) = (ai as u32, 0);
            while let Some(&(x, y)) = active.get(ai)
                && (y * wt + x) as usize == lin
            {
                (ai, lin, n) = (ai + 1, lin + 1, n + 1);
            }
            add(
                &mut a,
                [u32::from(expand), if expand { 0 } else { start }, n],
            );
            if expand {
                add(&mut b, [0, start, n]);
            }
        }
    }
    (a, b)
}

fn ensure_inner(ctx: Raw, rtv: Raw, overwrite_all: bool) -> Option<bool> {
    let [dev, _, c, ctx2] = (*D3D.read().unwrap())?;
    (!rtv.is_null() && ctx as usize == c).then_some(())?;
    let mut res_ptr = std::ptr::null_mut();
    unsafe { com!(slot(rtv, 7), (Raw, *mut Raw) -> (), rtv, &mut res_ptr) };
    (!res_ptr.is_null()).then_some(())?;
    unsafe { release(res_ptr) };
    let mut g = texs()?;
    let t = g
        .iter_mut()
        .find(|t| t.res == res_ptr as usize && (t.pool == 0 || t.clear.is_some()))?;
    let (dev, ctx2, [_, _, _, _, wt, ht, total]) = (dev as Raw, ctx2 as Raw, t.dim);
    let full: [&[u32]; 3] = [&[0], &[0], &[total]];
    unsafe {
        if t.pool == 0 {
            let p = create_buf(dev, total * TILE as u32, 0x20000)?;
            if map_tiles(ctx2, res_ptr, total, p, full) {
                barrier(ctx2, res_ptr);
                t.pool = p as usize;
            } else {
                release(p);
            }
            return Some(true);
        }
        let clr = t.clear?;
        let f = FRAME.load(Relaxed);
        if t.warm.0 == 0 || t.warm.1 == f {
            if t.warm.0 == 0 {
                crate::frame::hold(150);
                t.warm = (1, f);
            }
            return Some(false);
        }
        t.warm = (t.warm.0.saturating_add(1), f);
        let (p, need) = (t.pool as Raw, t.active.len() as u32 + 1);
        let sz = |n: u32| {
            com!(slot(ctx2, 138), (Raw, Raw, u64) -> HRESULT, ctx2, p, u64::from(n) * TILE as u64)
                >= 0
        };
        if t.warm.0 < 5 {
            if t.warm.0 >= 3 {
                let _ = sz((total * (u32::from(t.warm.0) - 2) / 3).max(need));
            }
            return Some(false);
        }
        let mut ok = sz(total);
        if ok && overwrite_all {
            ok = map_tiles(ctx2, res_ptr, total, p, full);
        } else if ok {
            let (p1, p2) = encode_ranges(wt, ht, &t.active, true);
            ok = map_tiles(ctx2, res_ptr, total, p, p1.each_ref().map(Vec::as_slice));
            if ok {
                barrier(ctx2, res_ptr);
                com!(original(ctx, 50), (Raw, Raw, *const f32) -> (), ctx, rtv, clr.as_ptr());
                ok = map_tiles(ctx2, res_ptr, total, p, p2.each_ref().map(Vec::as_slice));
            }
        }
        if ok {
            barrier(ctx2, res_ptr);
            t.active.clear();
            (t.clear, t.warm) = (None, (0, 0));
        }
        Some(ok)
    }
}

unsafe fn scan_active(
    dev: Raw,
    ctx: Raw,
    res: Raw,
    [w, h, tw, th, wt, ht, _]: [u32; 7],
) -> Option<Scan> {
    let (mut stg, desc) = (
        std::ptr::null_mut(),
        [w, th, 1, 1, 10, 1, 0, 3, 0, 0x20000, 0],
    );
    let hr = unsafe {
        com!(original(dev, 5), (Raw, *const u32, *const c_void, *mut Raw) -> HRESULT, dev, desc.as_ptr(), std::ptr::null(), &mut stg)
    };
    (hr >= 0 && !stg.is_null()).then_some(())?;
    let (mut ref_px, mut active, mut first_c, mut ok) = ([0u8; 8], Vec::new(), None, true);
    for ty in (0..ht).rev() {
        let (y0, y1) = (ty * th, ((ty + 1) * th).min(h));
        let bx = [0, y0, 0, w, y1, 1];
        unsafe {
            com!(slot(ctx, 46), (Raw, Raw, u32, u32, u32, u32, Raw, u32, *const u32) -> (), ctx, stg, 0, 0, 0, 0, res, 0, bx.as_ptr())
        };
        let mut mp = [0usize; 2];
        let mhr = unsafe {
            com!(slot(ctx, 14), (Raw, Raw, u32, u32, u32, *mut [usize; 2]) -> HRESULT, ctx, stg, 0, 1, 0, &mut mp)
        };
        if mhr < 0 || mp[0] == 0 {
            ok = false;
            break;
        }
        let (base, pitch, bh) = (mp[0] as *const u8, mp[1] & 0xffff_ffff, (y1 - y0) as usize);
        if ty == ht - 1 {
            ref_px.copy_from_slice(unsafe {
                std::slice::from_raw_parts(base.add((bh - 1) * pitch + (w - 1) as usize * 8), 8)
            });
        }
        for tx in (0..wt).rev() {
            let (x0, x1) = ((tx * tw) as usize, ((tx + 1) * tw).min(w) as usize);
            let same = (0..bh).all(|y| {
                unsafe { std::slice::from_raw_parts(base.add(y * pitch + x0 * 8), (x1 - x0) * 8) }
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .all(|c| *c == ref_px)
            });
            if !same {
                active.push((tx, ty));
            } else if first_c.is_none() && (tx + 1) * tw <= w && (ty + 1) * th <= h {
                first_c = Some((tx, ty));
            }
        }
        unsafe { com!(slot(ctx, 15), (Raw, Raw, u32) -> (), ctx, stg, 0) };
    }
    unsafe { release(stg) };
    active.reverse();
    ok.then_some((ref_px, active, first_c?))
}

unsafe fn compact_one(dev: Raw, ctx: Raw, ctx2: Raw, t: &mut Tex) -> Option<u64> {
    let (res_ptr, [_, _, _, _, wt, ht, total]) = (t.res as Raw, t.dim);
    let (ref_px, active, (cx, cy)) = unsafe { scan_active(dev, ctx, res_ptr, t.dim) }?;
    let clear = px_to_f32(ref_px)?;
    let (needed, freed) = (
        active.len() as u32 + 1,
        total.saturating_sub(active.len() as u32 + 1),
    );
    (freed >= 64).then_some(())?;
    let lb =
        (!active.is_empty()).then(|| unsafe { create_buf(dev, (active.len() * TILE) as u32, 0) });
    if !active.is_empty() && lb.flatten().is_none() {
        return None;
    }
    let (lb, (ranges, _)) = (lb.flatten(), encode_ranges(wt, ht, &active, false));
    let tile = vec![ref_px; TILE / 8];
    let mut ok = false;
    unsafe {
        if let Some(b) = lb {
            copy_tiles(ctx2, res_ptr, &active, b, 4);
        }
        if let Some(p) = create_buf(dev, needed * TILE as u32, 0x20000) {
            if map_tiles(
                ctx2,
                res_ptr,
                total,
                p,
                ranges.each_ref().map(Vec::as_slice),
            ) {
                barrier(ctx2, res_ptr);
                com!(slot(ctx2, 137), (Raw, Raw, *const [u32; 4], *const [u32; 4], *const c_void, u32) -> (), ctx2, res_ptr, &[cx, cy, 0, 0], &[1, 0, 0, 0], tile.as_ptr().cast(), 0);
                if let Some(b) = lb {
                    copy_tiles(ctx2, res_ptr, &active, b, 2);
                }
                barrier(ctx2, res_ptr);
                release(t.pool as Raw);
                (t.pool, t.active, t.clear, t.warm, ok) =
                    (p as usize, active, Some(clear), (0, 0), true);
            } else {
                release(p);
            }
        }
        if let Some(b) = lb {
            release(b);
        }
    }
    ok.then_some(u64::from(freed))
}

/// Losslessly compact full tracked RGBA16F targets while parked by aliasing constant tiles
/// onto one 64 KiB physical tile and releasing the oversized tile pool. Main thread only.
pub fn compact_idle() {
    crate::d3d_shader::log_stats();
    let Some([dev, _, ctx, ctx2]) = *D3D.read().unwrap() else {
        return;
    };
    // Flush destroys what the engine has released, so every texture below stays alive.
    unsafe { com!(slot(ctx as Raw, 111), (Raw) -> (), ctx as Raw) };
    let Some(mut g) = texs() else { return };
    let (mut saved, mut count) = (0u64, 0usize);
    for t in g.iter_mut().filter(|t| t.pool != 0 && t.clear.is_none()) {
        if let Some(f) = unsafe { compact_one(dev as Raw, ctx as Raw, ctx2 as Raw, t) } {
            (saved, count) = (saved + f, count + 1);
        }
    }
    if count > 0 {
        let mib = (saved * TILE as u64) as f64 / 1_048_576.0;
        line(format_args!(
            "d3d_tile: compacted {count} texture(s), freed {mib:.1} MiB of tile pools"
        ));
    }
}

// The view can fit the device even when a render target for that view is too large.
unsafe extern "system" fn picture_texture<const DEFER_ATLAS: bool>(
    dev: Raw,
    desc: *const u32,
    init: *const c_void,
    out: *mut Raw,
) -> HRESULT {
    if DEFER_ATLAS && unsafe { atlas::create(dev, desc, init, out) } {
        return 0;
    }
    let hr = unsafe {
        com!(original(dev, 5), (Raw, *const u32, *const c_void, *mut Raw) -> HRESULT, dev, desc, init, out)
    };
    if hr == crate::d3d::E_INVALIDARG && init.is_null() && !desc.is_null() && !out.is_null() {
        // SAFETY: the first two fields of D3D11_TEXTURE2D_DESC are Width and Height.
        let (w, h) = unsafe { (*desc, *desc.add(1)) };
        if w.max(h) > 16384 {
            crate::headless::too_large(w, h);
        }
    }
    hr
}

unsafe extern "system" fn dev_create_tex2d(
    dev: Raw,
    desc: *const u32,
    init: *const c_void,
    out: *mut Raw,
) -> HRESULT {
    let orig = unsafe { original(dev, 5) };
    let created = (|| -> Option<()> {
        let [d0, dev2, _, _] = (*D3D.read().unwrap())?;
        (dev as usize == d0 && !desc.is_null() && !out.is_null() && init.is_null()).then_some(())?;
        let d = unsafe { std::slice::from_raw_parts(desc, 11) };
        let ok_d = [d[2], d[3], d[4], d[5], d[7], d[8], d[9]] == [1, 1, 10, 1, 0, 0x28, 0]
            && (d[10] & !1) == 0
            && u64::from(d[0]) * u64::from(d[1]) >= 2 << 20;
        ok_d.then_some(())?;
        let mut td = [0u32; 11];
        td.copy_from_slice(d);
        td[10] = 0x40000;
        let hr = unsafe {
            com!(orig, (Raw, *const u32, *const c_void, *mut Raw) -> HRESULT, dev, td.as_ptr(), std::ptr::null(), out)
        };
        (hr >= 0 && !unsafe { *out }.is_null()).then_some(())?;
        let (tex, dev2, mut total, mut cnt, mut pm, mut sh, mut sub) = (
            unsafe { *out },
            dev2 as Raw,
            0u32,
            1u32,
            [0u32; 3],
            [0u32; 3],
            [0u32; 3],
        );
        unsafe {
            com!(slot(dev2, 52), (Raw, Raw, *mut u32, *mut [u32; 3], *mut [u32; 3], *mut u32, u32, *mut [u32; 3]) -> (), dev2, tex, &mut total, &mut pm, &mut sh, &mut cnt, 0, &mut sub)
        };
        let (wt, ht) = (sub[0], sub[1] & 0xffff);
        let tracked = total != 0 && sh[0] != 0 && sh[1] != 0 && wt * ht == total
            && unsafe { query(tex, &DN) }.is_some_and(|n| unsafe {
                let mut id = 0;
                let hr = com!(slot(n, 3), (Raw, unsafe extern "system" fn(*mut c_void), *mut c_void, *mut u32) -> HRESULT, n, drop_tex, tex, &mut id);
                release(n);
                hr >= 0
            });
        if !tracked {
            unsafe {
                release(tex);
                *out = std::ptr::null_mut();
            }
            return None;
        }
        let dim = [d[0], d[1], sh[0], sh[1], wt, ht, total];
        if let Some(mut g) = texs() {
            g.push(Tex {
                res: tex as usize,
                dim,
                pool: 0,
                active: Vec::new(),
                clear: None,
                warm: (0, 0),
            });
        }
        Some(())
    })();
    if created.is_some() {
        0
    } else {
        unsafe {
            com!(orig, (Raw, *const u32, *const c_void, *mut Raw) -> HRESULT, dev, desc, init, out)
        }
    }
}

fn filter_rtvs(ctx: Raw, num: u32, rtvs: *const Raw, buf: &mut [Raw; 8]) -> *const Raw {
    if rtvs.is_null() || num > 8 {
        return rtvs;
    }
    let mut masked = false;
    for (i, &v) in unsafe { std::slice::from_raw_parts(rtvs, num as usize) }
        .iter()
        .enumerate()
    {
        let keep = ensure_inner(ctx, v, false).unwrap_or(true);
        buf[i] = if keep { v } else { std::ptr::null_mut() };
        masked |= !keep;
    }
    if masked { buf.as_ptr() } else { rtvs }
}

unsafe extern "system" fn ctx_om_rtv(ctx: Raw, n: u32, r: *const Raw, d: Raw) {
    let mut buf = [std::ptr::null_mut(); 8];
    let r = filter_rtvs(ctx, n, r, &mut buf);
    unsafe { com!(original(ctx, 33), (Raw, u32, *const Raw, Raw) -> (), ctx, n, r, d) };
}

#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn ctx_om_rtv_uav(
    c: Raw,
    nr: u32,
    r: *const Raw,
    d: Raw,
    us: u32,
    nu: u32,
    u: *const Raw,
    cnt: *const u32,
) {
    let mut buf = [std::ptr::null_mut(); 8];
    let r = filter_rtvs(c, nr, r, &mut buf);
    unsafe {
        com!(original(c, 34), (Raw, u32, *const Raw, Raw, u32, u32, *const Raw, *const u32) -> (), c, nr, r, d, us, nu, u, cnt)
    };
}

unsafe extern "system" fn ctx_clear_rtv(ctx: Raw, rtv: Raw, clr: *const f32) {
    if ensure_inner(ctx, rtv, true).unwrap_or(true) {
        unsafe { com!(original(ctx, 50), (Raw, Raw, *const f32) -> (), ctx, rtv, clr) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_texture_destroyed_while_the_list_is_locked_is_forgotten_at_its_next_use() {
        let mut g = texs().unwrap();
        g.push(Tex {
            res: 0x10,
            dim: [0; 7],
            pool: 0,
            active: Vec::new(),
            clear: None,
            warm: (0, 0),
        });
        unsafe { drop_tex(0x10 as *mut c_void) };
        drop(g);
        assert!(texs().unwrap().is_empty());
    }

    #[test]
    fn encodes_compact_and_expand_bijection_and_decodes_evsm_pixel() {
        let eq = |r: &Ranges, exp: [&[u32]; 3]| assert_eq!([&r[0][..], &r[1][..], &r[2][..]], exp);
        let (act, cn) = ([(1, 0), (2, 0), (0, 1)], &[1, 2, 1, 1, 3][..]);
        eq(
            &encode_ranges(4, 2, &act, false).0,
            [&[4, 0, 4, 0, 4], &[3, 0, 3, 2, 3], cn],
        );
        let (p1, p2) = encode_ranges(4, 2, &act, true);
        eq(&p1, [&[0, 1, 0, 1, 0], &[3, 0, 4, 0, 5], cn]);
        eq(&p2, [&[2, 0, 2, 0, 2], &[0, 0, 0, 2, 0], cn]);
        let px = px_to_f32(0x0102_9c05_7bea_5bf5u64.to_le_bytes()).unwrap();
        assert_eq!(
            (px[0], px[1], px[3]),
            (254.625, 64832.0, 258.0 * f32::from_bits(0x3380_0000))
        );
        assert!(
            (px[2] + 0.003_925_323_5).abs() < 1e-7
                && px_to_f32([0, 0x7e, 0, 0, 0, 0, 0, 0]).is_none()
        );
    }
}
