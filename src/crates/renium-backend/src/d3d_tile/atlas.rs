//! Studio can reserve 273 MiB of local shadow textures without using them.
//! Keep the clear color until a draw or a shader needs the texture. Studio
//! owns the original views throughout.
//! Identify them by the full D3D11 descriptor and a destruction notification.
//! All shader stages and color slots on the immediate context see the full view.
use super::*;
use crate::d3d::Owned;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicUsize, Ordering::*};

static TEXTURES: [Texture; 3] = [
    Texture::new(4096, 7680),
    Texture::new(3072, 2176),
    Texture::new(2080, 2080),
];
const KEYS: [Guid; 2] = [
    guid(0x1e185ba2, 0xe7ee, 0x4aad, 0xa8684ad205dce803),
    guid(0xcaaa1baf, 0xed74, 0x4129, 0x8b39e4f6db4c04b3),
];

// Track one of each size. Concurrent duplicates and drivers without a
// destruction notification use ordinary textures.
struct Texture {
    desc: [u32; 11],
    tex: AtomicUsize,
    view: [AtomicUsize; 2],
    bound: AtomicUsize,
    state: Mutex<Atlas>,
}

impl Texture {
    const fn new(w: u32, h: u32) -> Self {
        Self {
            desc: [w, h, 1, 1, 10, 1, 0, 0, 40, 0, 1],
            tex: AtomicUsize::new(0),
            view: [const { AtomicUsize::new(0) }; 2],
            bound: AtomicUsize::new(0),
            state: Mutex::new(Atlas::empty()),
        }
    }
}

struct Atlas {
    color: Option<[f32; 4]>,
    full: [usize; 2],
}

fn texture(tex: Raw) -> Option<&'static Texture> {
    TEXTURES
        .iter()
        .find(|t| t.tex.load(Acquire) == tex as usize)
}

unsafe extern "system" fn gone(tex: Raw) {
    if let Some(t) = texture(tex) {
        for v in &t.view {
            v.store(0, Release);
        }
        t.bound.store(0, Release);
        t.tex.store(0, Release);
    }
}

pub(super) unsafe fn create(
    dev: Raw,
    desc: *const u32,
    init: *const c_void,
    out: *mut Raw,
) -> bool {
    if !init.is_null() || desc.is_null() || out.is_null() {
        return false;
    }
    // SAFETY: D3D11_TEXTURE2D_DESC consists of eleven 32-bit fields.
    let desc = unsafe { &*desc.cast::<[u32; 11]>() };
    let Some(t) = TEXTURES.iter().find(|t| *desc == t.desc) else {
        return false;
    };
    if t.tex.load(Acquire) != 0 {
        return false;
    }
    let mut tiny = t.desc;
    tiny[..2].fill(1);
    // SAFETY: CreateTexture2D and ID3DDestructionNotifier. The engine gets
    // this texture only once the driver has accepted the callback.
    unsafe {
        if com!(original(dev, 5), (Raw, *const u32, *const c_void, *mut Raw) -> HRESULT, dev, tiny.as_ptr(), init, out)
            < 0
        {
            return false;
        }
        let tex = *out;
        if let Some(n) = query(tex, &DN) {
            let mut id = 0;
            let reserved = t
                .tex
                .compare_exchange(0, tex as usize, AcqRel, Acquire)
                .is_ok();
            let tracked = reserved
                && com!(slot(n, 3), (Raw, unsafe extern "system" fn(Raw), Raw, *mut u32) -> HRESULT, n, gone, tex, &mut id)
                    >= 0;
            release(n);
            if tracked {
                *t.state.lock().unwrap() = Atlas::empty();
                return true;
            }
            if reserved {
                t.tex.store(0, Release);
            }
        }
        release(tex);
        *out = null_mut();
    }
    false
}

// Studio creates one regular 2D view of each kind, over the only mip.
pub(super) unsafe extern "system" fn view<const AT: usize>(
    dev: Raw,
    tex: Raw,
    desc: *const u32,
    out: *mut Raw,
) -> HRESULT {
    // SAFETY: CreateRenderTargetView (9) or CreateShaderResourceView (7).
    let hr = unsafe {
        com!(original(dev, AT), (Raw, Raw, *const u32, *mut Raw) -> HRESULT, dev, tex, desc, out)
    };
    if hr >= 0
        && !out.is_null()
        && let Some(t) = texture(tex)
    {
        t.view[usize::from(AT == 7)].store(unsafe { *out } as usize, Release);
    }
    hr
}

impl Atlas {
    const fn empty() -> Self {
        Self {
            color: None,
            full: [0; 2],
        }
    }

    // SetPrivateDataInterface holds both views on the small texture. The
    // views own the full texture, so all three die with Studio's original.
    unsafe fn make(&mut self, ctx: Raw, tex: Raw, desc: &[u32; 11]) -> bool {
        unsafe {
            let mut dev = Owned(null_mut());
            com!(slot(ctx, 3), (Raw, *mut Raw) -> (), ctx, &mut dev.0);
            let mut full = Owned(null_mut());
            if com!(original(dev.0, 5), (Raw, *const u32, *const c_void, *mut Raw) -> HRESULT, dev.0, desc.as_ptr(), null(), &mut full.0)
                < 0
            {
                return false;
            }
            let mut views = [0; 2];
            for (i, at) in [9, 7].into_iter().enumerate() {
                let mut v = Owned(null_mut());
                if com!(original(dev.0, at), (Raw, Raw, *const u32, *mut Raw) -> HRESULT, dev.0, full.0, null(), &mut v.0)
                    < 0
                    || com!(slot(tex, 6), (Raw, *const Guid, Raw) -> HRESULT, tex, &KEYS[i], v.0)
                        < 0
                {
                    return false;
                }
                views[i] = v.0 as usize;
            }
            if let Some(color) = self.color {
                com!(original(ctx, 50), (Raw, Raw, *const f32) -> (), ctx, views[0] as Raw, color.as_ptr());
            }
            self.full = views;
        }
        true
    }
}

enum Usage {
    Clear(*const f32),
    Bind,
    Draw,
    Sample,
}

// A view may die before its texture and its address be reused. GetResource
// confirms the match and keeps the atlas alive throughout this call.
unsafe fn resolve(ctx: Raw, v: Raw, usage: Usage) -> Raw {
    let index = usize::from(matches!(usage, Usage::Sample));
    if v.is_null() {
        return v;
    }
    let Some(t) = TEXTURES
        .iter()
        .find(|t| t.view[index].load(Acquire) == v as usize)
    else {
        return v;
    };
    unsafe {
        let mut tex = Owned(null_mut());
        com!(slot(v, 7), (Raw, *mut Raw) -> (), v, &mut tex.0);
        if tex.0 as usize != t.tex.load(Acquire) {
            return v;
        }
        let mut atlas = t.state.lock().unwrap();
        if atlas.full[0] != 0 {
            return atlas.full[index] as Raw;
        }
        match usage {
            Usage::Clear(color) => atlas.color = Some(*color.cast()),
            Usage::Bind => t.bound.store(ctx as usize, Release),
            Usage::Draw | Usage::Sample => {
                if atlas.make(ctx, tex.0, &t.desc) {
                    return atlas.full[index] as Raw;
                }
                crate::headless::too_large(t.desc[0], t.desc[1]);
            }
        }
        v
    }
}

pub(super) unsafe extern "system" fn clear(ctx: Raw, v: Raw, color: *const f32) {
    unsafe {
        let v = resolve(ctx, v, Usage::Clear(color));
        com!(original(ctx, 50), (Raw, Raw, *const f32) -> (), ctx, v, color);
    }
}

pub(super) unsafe fn target(
    ctx: Raw,
    n: u32,
    r: *const Raw,
    depth: Raw,
    sub: &mut [Raw; 8],
) -> *const Raw {
    if n == u32::MAX {
        // D3D11_KEEP_RENDER_TARGETS_AND_DEPTH_STENCIL
        return r;
    }
    for t in &TEXTURES {
        if t.bound.load(Acquire) == ctx as usize {
            t.bound.store(0, Release);
        }
    }
    // Depth and other color buffers need matching dimensions at bind time.
    if !r.is_null() && (1..=8).contains(&n) {
        for (i, dst) in sub[..n as usize].iter_mut().enumerate() {
            let usage = if n == 1 && depth.is_null() {
                Usage::Bind
            } else {
                Usage::Draw
            };
            *dst = unsafe { resolve(ctx, *r.add(i), usage) };
        }
        return sub.as_ptr();
    }
    r
}

pub(super) unsafe fn draw(ctx: Raw) {
    let Some(t) = TEXTURES
        .iter()
        .find(|t| t.bound.load(Acquire) == ctx as usize)
    else {
        return;
    };
    t.bound.store(0, Release);
    // The first pass may just clear the atlas. Rebind the full view only
    // before submitting the first actual draw to this target.
    unsafe {
        let mut bound = Owned(null_mut());
        com!(slot(ctx, 89), (Raw, u32, *mut Raw, *mut Raw) -> (), ctx, 1, &mut bound.0, null_mut());
        let target = resolve(ctx, bound.0, Usage::Draw);
        if target != bound.0 {
            com!(original(ctx, 33), (Raw, u32, *const Raw, Raw) -> (), ctx, 1, &target, null_mut());
        }
    }
}

pub(super) unsafe extern "system" fn sample<const AT: usize>(
    ctx: Raw,
    first: u32,
    n: u32,
    views: *const Raw,
) {
    let mut slots;
    let mut input = views;
    unsafe {
        if !views.is_null() && n <= 128 {
            let wanted = std::slice::from_raw_parts(views, n as usize);
            if TEXTURES.iter().any(|t| {
                let v = t.view[1].load(Acquire);
                v != 0 && wanted.contains(&(v as Raw))
            }) {
                slots = [null_mut(); 128];
                for (i, &item) in wanted.iter().enumerate() {
                    slots[i] = resolve(ctx, item, Usage::Sample);
                }
                input = slots.as_ptr();
            }
        }
        com!(original(ctx, AT), (Raw, u32, u32, *const Raw) -> (), ctx, first, n, input);
    }
}
