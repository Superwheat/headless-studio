//! Lazy D3D11 shader materialization for `shaders_d3d11.pack` shaders.
//!
//! Studio calls `Create{Vertex,Pixel,Compute,...}Shader` for ~1,361 DXBC blobs from
//! `shaders_d3d11.pack` at startup even though an Edit scene binds <100, committing ~80 MiB of
//! private GPU driver shader-compiler memory for unused shaders. Matching pack shaders receive
//! a lightweight `ID3D11DeviceChild` COM stub storing `(file_offset, byte_len)` and materialize
//! the real D3D11 shader on first `*SetShader` bind.
use crate::d3d::{Guid, HRESULT, Raw, S_OK, original, release, shadow_inner, slot};
use crate::trace::line;
use core::ffi::c_void;
use std::fs::File;
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::*};
use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};

const fn guid(a: u32, b: u16, c: u16, d: u64) -> Guid {
    Guid(a, b, c, d.to_be_bytes())
}

const IID_IUNKNOWN: Guid = guid(0x00000000, 0x0000, 0x0000, 0xc000000000000046);
const IID_DEVICE_CHILD: Guid = guid(0x1841e5c8, 0x16b0, 0x489b, 0xbcc844cfb0d5deae);
const IID_VS: Guid = guid(0x3b301d64, 0xd678, 0x4289, 0x889722f8928b72f3);
const IID_GS: Guid = guid(0x38325b96, 0xeffb, 0x4022, 0xba022e795b70275c);
const IID_PS: Guid = guid(0xea82e40d, 0x51dc, 0x4f33, 0x93d4db7c9125ae8c);
const IID_HS: Guid = guid(0x8e5c6061, 0x628a, 0x4c8e, 0x8264bbe45cb3d5dd);
const IID_DS: Guid = guid(0xf582c508, 0x0f36, 0x490c, 0x997731eece268cfa);
const IID_CS: Guid = guid(0x4f5b196e, 0xc2bd, 0x495e, 0xbd011fded38e4969);
const WKPDID_DEBUG_NAME: Guid = guid(0x429b8c22, 0x9188, 0x4b0c, 0x8742acb0bf85c200);

const E_NOINTERFACE: HRESULT = 0x8000_4002u32 as i32;
const E_POINTER: HRESULT = 0x8000_4003u32 as i32;
const DXGI_ERROR_NOT_FOUND: HRESULT = 0x887A_0002u32 as i32;

macro_rules! com {
    ($fp:expr, ($($t:ty),*) -> $r:ty, $($a:expr),*) => {
        std::mem::transmute::<usize, unsafe extern "system" fn($($t),*) -> $r>($fp)($($a),*)
    };
}

struct State {
    file: File,
    index: Vec<([u8; 16], u32, u32)>, // (dxbc_digest, byte_len, file_off)
}

static STATE: OnceLock<Option<State>> = OnceLock::new();
static DEFERRED: AtomicUsize = AtomicUsize::new(0);
static MATERIALIZED: AtomicUsize = AtomicUsize::new(0);
static PASSTHROUGH: AtomicUsize = AtomicUsize::new(0);
static LOGGED: AtomicUsize = AtomicUsize::new(0);

#[repr(transparent)]
struct Vt([*const c_void; 7]);
unsafe impl Sync for Vt {}

#[repr(C)]
struct LazyShader {
    vtable: *const Vt,
    refs: AtomicU32,
    /// Its own: headless, and a graphics driver that was reset, take the engine to another one.
    dev: Raw,
    kind: u8, // ID3D11Device slot: 12=VS, 13=GS, 15=PS, 16=HS, 17=DS, 18=CS
    off: u32,
    len: u32,
    real: OnceLock<usize>,
}

static STUB_VT: Vt = Vt([
    stub_qi as *const c_void,
    stub_add_ref as *const c_void,
    stub_release as *const c_void,
    stub_get_device as *const c_void,
    stub_get_private as *const c_void,
    stub_set_private as *const c_void,
    stub_set_private_iface as *const c_void,
]);

fn index_pack(data: &[u8]) -> Vec<([u8; 16], u32, u32)> {
    let (mut out, mut i) = (Vec::new(), 0usize);
    while i + 32 <= data.len() {
        if &data[i..i + 4] == b"DXBC" {
            let len = u32::from_le_bytes(data[i + 24..i + 28].try_into().unwrap()) as usize;
            if (32..=2 << 20).contains(&len) && i + len <= data.len() {
                out.push((
                    data[i + 4..i + 20].try_into().unwrap(),
                    len as u32,
                    i as u32,
                ));
                i += len;
                continue;
            }
        }
        i += 4;
    }
    out.sort_unstable_by_key(|&(d, l, _)| (d, l));
    out
}

fn lookup_pack(index: &[([u8; 16], u32, u32)], bc: &[u8]) -> Option<(u32, u32)> {
    if bc.len() < 32 || &bc[0..4] != b"DXBC" {
        return None;
    }
    let len = u32::from_le_bytes(bc[24..28].try_into().unwrap());
    if len as usize != bc.len() {
        return None;
    }
    let key: ([u8; 16], u32) = (bc[4..20].try_into().unwrap(), len);
    let pos = index.binary_search_by_key(&key, |&(d, l, _)| (d, l)).ok()?;
    Some((index[pos].2, index[pos].1))
}

fn read_exact_at(file: &File, mut off: u64, mut dst: &mut [u8]) -> bool {
    while !dst.is_empty() {
        match file.seek_read(dst, off) {
            Ok(0) | Err(_) => return false,
            Ok(n) => {
                off += n as u64;
                dst = &mut dst[n..];
            }
        }
    }
    true
}

fn materialize(s: &LazyShader) -> Raw {
    let p = *s.real.get_or_init(|| {
        let Some(st) = state() else {
            return 0;
        };
        let mut buf = vec![0u8; s.len as usize];
        if !read_exact_at(&st.file, u64::from(s.off), &mut buf) {
            return 0;
        }
        let (dev, mut out) = (s.dev, std::ptr::null_mut());
        let hr = unsafe {
            com!(original(dev, s.kind as usize), (Raw, *const u8, usize, Raw, *mut Raw) -> HRESULT, dev, buf.as_ptr(), buf.len(), std::ptr::null_mut(), &mut out)
        };
        if hr >= 0 && !out.is_null() {
            MATERIALIZED.fetch_add(1, Relaxed);
            out as usize
        } else {
            0
        }
    });
    p as Raw
}

#[inline]
fn unwrap_shader(shader: Raw) -> Raw {
    if !shader.is_null() && unsafe { *(shader as *const usize) } == (&raw const STUB_VT) as usize {
        materialize(unsafe { &*(shader as *const LazyShader) })
    } else {
        shader
    }
}

unsafe extern "system" fn stub_qi(this: Raw, iid: *const Guid, out: *mut Raw) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    if iid.is_null() {
        unsafe { *out = std::ptr::null_mut() };
        return E_NOINTERFACE;
    }
    let (s, g) = unsafe { (&*(this as *const LazyShader), *iid) };
    let kind_iid = match s.kind {
        12 => IID_VS,
        13 => IID_GS,
        15 => IID_PS,
        16 => IID_HS,
        17 => IID_DS,
        _ => IID_CS,
    };
    if g == IID_IUNKNOWN || g == IID_DEVICE_CHILD || g == kind_iid {
        unsafe { stub_add_ref(this) };
        unsafe { *out = this };
        return S_OK;
    }
    let real = materialize(s);
    if real.is_null() {
        unsafe { *out = std::ptr::null_mut() };
        return E_NOINTERFACE;
    }
    unsafe { com!(slot(real, 0), (Raw, *const Guid, *mut Raw) -> HRESULT, real, iid, out) }
}

unsafe extern "system" fn stub_add_ref(this: Raw) -> u32 {
    unsafe { &*(this as *const LazyShader) }
        .refs
        .fetch_add(1, Relaxed)
        + 1
}

unsafe extern "system" fn stub_release(this: Raw) -> u32 {
    let prev = unsafe { &*(this as *const LazyShader) }
        .refs
        .fetch_sub(1, AcqRel);
    if prev == 1 {
        let boxed = unsafe { Box::from_raw(this as *mut LazyShader) };
        if let Some(&p) = boxed.real.get()
            && p != 0
        {
            unsafe { release(p as Raw) };
        }
        unsafe { release(boxed.dev) };
    }
    prev - 1
}

unsafe extern "system" fn stub_get_device(this: Raw, out: *mut Raw) {
    if out.is_null() {
        return;
    }
    let dev = unsafe { &*(this as *const LazyShader) }.dev;
    unsafe {
        com!(slot(dev, 1), (Raw) -> u32, dev);
        *out = dev;
    }
}

unsafe extern "system" fn stub_get_private(
    this: Raw,
    guid: *const Guid,
    sz: *mut u32,
    data: *mut c_void,
) -> HRESULT {
    let s = unsafe { &*(this as *const LazyShader) };
    let Some(&p) = s.real.get().filter(|&&p| p != 0) else {
        return DXGI_ERROR_NOT_FOUND;
    };
    unsafe {
        com!(slot(p as Raw, 4), (Raw, *const Guid, *mut u32, *mut c_void) -> HRESULT, p as Raw, guid, sz, data)
    }
}

unsafe extern "system" fn stub_set_private(
    this: Raw,
    guid: *const Guid,
    sz: u32,
    data: *const c_void,
) -> HRESULT {
    let s = unsafe { &*(this as *const LazyShader) };
    if s.real.get().is_none() && !guid.is_null() && unsafe { *guid } == WKPDID_DEBUG_NAME {
        return S_OK;
    }
    let r = materialize(s);
    if r.is_null() {
        return E_POINTER;
    }
    unsafe {
        com!(slot(r, 5), (Raw, *const Guid, u32, *const c_void) -> HRESULT, r, guid, sz, data)
    }
}

unsafe extern "system" fn stub_set_private_iface(
    this: Raw,
    guid: *const Guid,
    data: Raw,
) -> HRESULT {
    let r = materialize(unsafe { &*(this as *const LazyShader) });
    if r.is_null() {
        return E_POINTER;
    }
    unsafe { com!(slot(r, 6), (Raw, *const Guid, Raw) -> HRESULT, r, guid, data) }
}

unsafe extern "system" fn create_lazy<const SLOT: usize>(
    dev: Raw,
    bc: *const u8,
    len: usize,
    linkage: Raw,
    out: *mut Raw,
) -> HRESULT {
    if let Some(st) = state()
        && linkage.is_null()
        && !bc.is_null()
        && !out.is_null()
        && len >= 32
        && let Some((off, blen)) =
            lookup_pack(&st.index, unsafe { std::slice::from_raw_parts(bc, len) })
    {
        let stub = Box::new(LazyShader {
            vtable: &raw const STUB_VT,
            refs: AtomicU32::new(1),
            dev,
            kind: SLOT as u8,
            off,
            len: blen,
            real: OnceLock::new(),
        });
        unsafe { com!(slot(dev, 1), (Raw) -> u32, dev) };
        unsafe { *out = Box::into_raw(stub).cast() };
        DEFERRED.fetch_add(1, Relaxed);
        return S_OK;
    }
    PASSTHROUGH.fetch_add(1, Relaxed);
    unsafe {
        com!(original(dev, SLOT), (Raw, *const u8, usize, Raw, *mut Raw) -> HRESULT, dev, bc, len, linkage, out)
    }
}

unsafe extern "system" fn dev_create_deferred(dev: Raw, flags: u32, out: *mut Raw) -> HRESULT {
    let hr = unsafe { com!(original(dev, 27), (Raw, u32, *mut Raw) -> HRESULT, dev, flags, out) };
    if hr >= 0 && !out.is_null() && !unsafe { *out }.is_null() {
        let ch = [&ctx_hooks()[..], &crate::d3d_tile::map_hooks()].concat();
        if unsafe { shadow_inner(*out, 115, &ch, false) } == 0 {
            unsafe {
                release(*out);
                *out = std::ptr::null_mut();
            }
            return E_NOINTERFACE;
        }
    }
    hr
}

unsafe extern "system" fn set_shader<const SLOT: usize>(ctx: Raw, s: Raw, ci: *const Raw, n: u32) {
    let real = unwrap_shader(s);
    unsafe { com!(original(ctx, SLOT), (Raw, Raw, *const Raw, u32) -> (), ctx, real, ci, n) };
}

pub(crate) fn dev_hooks() -> [(usize, usize); 7] {
    [
        (12, create_lazy::<12> as *const () as usize),
        (13, create_lazy::<13> as *const () as usize),
        (15, create_lazy::<15> as *const () as usize),
        (16, create_lazy::<16> as *const () as usize),
        (17, create_lazy::<17> as *const () as usize),
        (18, create_lazy::<18> as *const () as usize),
        (27, dev_create_deferred as *const () as usize),
    ]
}

pub(crate) fn ctx_hooks() -> [(usize, usize); 6] {
    [
        (9, set_shader::<9> as *const () as usize),
        (11, set_shader::<11> as *const () as usize),
        (23, set_shader::<23> as *const () as usize),
        (60, set_shader::<60> as *const () as usize),
        (64, set_shader::<64> as *const () as usize),
        (69, set_shader::<69> as *const () as usize),
    ]
}

/// The pack's list of shaders, read once: ahead on another thread, or by whoever needs it first.
fn state() -> Option<&'static State> {
    let read = || {
        let path = std::env::current_exe().ok()?;
        let path = path.parent()?.join("shaders").join("shaders_d3d11.pack");
        let file = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .open(path)
            .ok()?;
        // SAFETY: the bundle file is open without write sharing. Drop the view after
        // indexing so even the shared pages needn't stay resident between pictures.
        let index = index_pack(&unsafe { memmap2::Mmap::map(&file) }.ok()?);
        line(format_args!(
            "d3d_shader: indexed {} pack shaders for lazy materialization",
            index.len()
        ));
        (!index.is_empty()).then_some(State { file, index })
    };
    STATE.get_or_init(read).as_ref()
}

pub(crate) fn read_ahead() {
    state();
}

pub(crate) fn init(dev: Raw) -> bool {
    !dev.is_null() && state().is_some()
}

pub(crate) fn log_stats() {
    let (d, m, p) = (
        DEFERRED.load(Relaxed),
        MATERIALIZED.load(Relaxed),
        PASSTHROUGH.load(Relaxed),
    );
    let key = (d << 20) ^ (m << 10) ^ p;
    if d + p > 0 && LOGGED.swap(key, Relaxed) != key {
        line(format_args!(
            "d3d_shader: deferred={d} materialized={m} passthrough={p}"
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_dxbc(tag: u8, len: usize) -> Vec<u8> {
        let mut v = vec![tag; len];
        v[0..4].copy_from_slice(b"DXBC");
        v[4..20].fill(tag);
        v[24..28].copy_from_slice(&(len as u32).to_le_bytes());
        v
    }

    #[test]
    fn indexes_dxbc_blobs_and_handles_stub_com_lifecycle() {
        let (a, b) = (fake_dxbc(0x11, 64), fake_dxbc(0x22, 96));
        let mut pack = vec![0u8; 16];
        pack.extend_from_slice(&a);
        pack.extend_from_slice(&[0u8; 8]);
        pack.extend_from_slice(&b);
        let idx = index_pack(&pack);
        assert_eq!(idx.len(), 2);
        assert_eq!(lookup_pack(&idx, &a), Some((16, 64)));
        assert_eq!(lookup_pack(&idx, &b), Some((88, 96)));
        assert_eq!(lookup_pack(&idx, &fake_dxbc(0x33, 64)), None);

        let stub = Box::into_raw(Box::new(LazyShader {
            vtable: &raw const STUB_VT,
            refs: AtomicU32::new(1),
            dev: std::ptr::null_mut(),
            kind: 15,
            off: 16,
            len: 64,
            real: OnceLock::new(),
        })) as Raw;
        let (mut out, mut sz) = (std::ptr::null_mut(), 0u32);
        unsafe {
            assert_eq!(stub_qi(stub, &IID_PS, &mut out), S_OK);
            assert_eq!(out, stub);
            assert_eq!(stub_qi(stub, &IID_IUNKNOWN, &mut out), S_OK);
            assert_eq!(
                stub_set_private(stub, &WKPDID_DEBUG_NAME, 3, c"ps".as_ptr().cast()),
                S_OK
            );
            assert_eq!(
                stub_get_private(stub, &WKPDID_DEBUG_NAME, &mut sz, std::ptr::null_mut()),
                DXGI_ERROR_NOT_FOUND
            );
            assert_eq!(
                (stub_release(stub), stub_release(stub), stub_release(stub)),
                (2, 1, 0)
            );
        }
    }
}
