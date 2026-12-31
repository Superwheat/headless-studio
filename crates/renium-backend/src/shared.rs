//! Studio finds a shared string by a hash of its bytes: a mesh, an object's tags or its attributes. Nearly
//! all are empty, and a place file, a new test or a player's first snapshot has one or more for every object.
//! Studio keeps an empty one ready, which much of its code hands out. What reads a file or copies a property
//! asks for the hash of nothing instead. That takes two blocks from pools that all threads share, and
//! finding the string takes a lock.
use crate::{frame::detour_near, speed::Speed};
use std::{
    mem::transmute,
    sync::atomic::{AtomicU32, AtomicUsize, Ordering::*},
};

/// A `std::string`. Up to 15 bytes lie in it, more on the heap.
#[repr(C)]
struct Text {
    inside: [u8; 16],
    len: usize,
    room: usize,
}

static READY: AtomicUsize = AtomicUsize::new(0);
static OWNERS: AtomicUsize = AtomicUsize::new(0);
static PLAIN: AtomicUsize = AtomicUsize::new(0);
static KIND: AtomicUsize = AtomicUsize::new(0);

/// See `shared_strings` of the manifest.
pub fn install(base: usize, rules: [u32; 6]) {
    if rules.contains(&0) || !Speed::EmptyShared.on() {
        return;
    }
    let [ready, owners, plain, plain_n, kind, kind_n] = rules.map(|n| n as usize);
    READY.store(base + ready, Relaxed);
    OWNERS.store(owners, Relaxed);
    // SAFETY: checked functions with so many bytes of whole instructions first, before Studio starts.
    unsafe {
        let hook = make as *const () as usize;
        detour_near(base, base + plain, plain_n, hook, &PLAIN);
        let hook = make_kind as *const () as usize;
        detour_near(base, base + kind, kind_n, hook, &KIND);
    }
}

/// Give `out` the ready string if `text` is empty and has nothing on the heap to free.
///
/// # Safety
/// `out` has room for a shared string, and `text` is a valid string.
unsafe fn empty(out: *mut usize, text: *const Text) -> bool {
    /// It stays, ours is one of its owners.
    static EMPTY: AtomicUsize = AtomicUsize::new(0);
    // SAFETY: as the caller says; a shared string counts its owners there.
    unsafe {
        if (*text).len != 0 || (*text).room > 15 {
            return false;
        }
        let mut string = EMPTY.load(Acquire);
        if string == 0 {
            type Ready = unsafe extern "C-unwind" fn(*mut usize) -> *mut usize;
            transmute::<usize, Ready>(READY.load(Relaxed))(&mut string);
            EMPTY.store(string, Release);
        }
        (*((string + OWNERS.load(Relaxed)) as *const AtomicU32)).fetch_add(1, Relaxed);
        *out = string;
        true
    }
}

unsafe extern "C-unwind" fn make(out: *mut usize, text: *mut Text) -> *mut usize {
    type Make = unsafe extern "C-unwind" fn(*mut usize, *mut Text) -> *mut usize;
    // SAFETY: Studio's own call.
    unsafe {
        if empty(out, text) {
            return out;
        }
        transmute::<usize, Make>(PLAIN.load(Relaxed))(out, text)
    }
}

/// Only the first kind has the ready string's hash.
unsafe extern "C-unwind" fn make_kind(out: *mut usize, text: *mut Text, kind: u32) -> *mut usize {
    type Make = unsafe extern "C-unwind" fn(*mut usize, *mut Text, u32) -> *mut usize;
    // SAFETY: as in `make`.
    unsafe {
        if kind == 0 && empty(out, text) {
            return out;
        }
        transmute::<usize, Make>(KIND.load(Relaxed))(out, text, kind)
    }
}
