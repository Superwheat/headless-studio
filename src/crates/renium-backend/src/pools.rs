//! The engine makes room for 120,000 small objects when it first needs one, most of them listeners
//! of signals, for sound's buffers, and for 1,024 pairs of colliding parts with each DataModel: 8 MB
//! in an editor and 10 in a Solo test, cleared one by one and hardly used. It asks its allocator when
//! a pool is full, so in headless they are full from the start.
//!
//! It also makes room for far more statistics, packets and moves of a mouse than there ever are, and
//! keeps the text of its settings: 5 MB in an editor and 8 in a server.
use crate::speed::Speed;
use serde::Deserialize;
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering::*};
use windows_sys::Win32::System::Memory::*;

/// See `Pools` in renium-prep.
#[derive(Default, Deserialize)]
pub struct Rules {
    shared: Vec<[u32; 3]>,
    collision: u32,
    #[serde(default)]
    atomic: u32,
    sound: [u32; 3],
    #[serde(default)]
    room: Vec<[u32; 2]>,
    #[serde(default)]
    bitstreams: [u32; 3],
    #[serde(default)]
    settings: [u32; 3],
    #[serde(default)]
    pairs: u32,
}

static MAKE_SOUND: AtomicUsize = AtomicUsize::new(0);
static END_SOUND: AtomicUsize = AtomicUsize::new(0);
static SOUND_SIZE: AtomicUsize = AtomicUsize::new(0);
static SOUND: AtomicUsize = AtomicUsize::new(0);
static MAKE_SETTINGS: AtomicUsize = AtomicUsize::new(0);
/// The owner of the text of Studio's settings.
static SETTINGS: AtomicUsize = AtomicUsize::new(0);
/// Where the owner has the `shared_ptr` to it, and the vftable of the text.
static TEXT: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

pub fn install(base: usize, rules: &Rules) {
    if rules.pairs != 0 && Speed::Pairs.on() {
        // From 16,384 pairs on the engine sorts all of them anew for every 16,384 more. Parts made on
        // one spot collide in pairs: 1,500 have a million, and it did nothing else for half a minute.
        // SAFETY: prep identifies the limit in mov eax or cmp r10d before any of this code runs.
        unsafe { crate::net::patch_code(base + rules.pairs as usize, &i32::MAX.to_le_bytes()) };
    }
    if !crate::headless::no_shell() {
        return;
    }
    if Speed::Room.on() {
        let [make, text, class] = rules.settings.map(|n| n as usize);
        // SAFETY: prep identifies the constants, branches and call before any of this code runs.
        unsafe {
            for &[at, n] in &rules.room {
                crate::net::patch_code(base + at as usize, &n.to_le_bytes());
            }
            // Keep each target and instruction length (je to jmp). Skip the pair in the
            // replication record only once both readers can do without it.
            let [a, b, pair] = rules.bitstreams;
            if pair != 0
                && crate::net::patch_code(base + a as usize, &[0xeb])
                && crate::net::patch_code(base + b as usize, &[0xeb])
            {
                crate::net::patch_code(base + pair as usize, &[0x90, 0xe9]);
            }
            if make != 0 {
                TEXT[0].store(text, Relaxed);
                TEXT[1].store(base + class, Relaxed);
                let hook = make_settings as *const () as usize;
                crate::frame::redirect_call(base, base + make, hook, &MAKE_SETTINGS);
            }
        }
    }
    if !Speed::FixedPools.on() {
        return;
    }
    for &[pool, guard, size] in &rules.shared {
        // SAFETY: a static of the mapped host image and its guard. The engine makes the pool itself
        // if it was first.
        unsafe {
            let guard = &*((base + guard as usize) as *const AtomicI32);
            if guard.compare_exchange(0, -1, AcqRel, Acquire).is_err() {
                continue;
            }
            let room = reserve(size as usize);
            if !full(room) {
                guard.store(0, Release);
                continue;
            }
            (*((base + pool as usize) as *const AtomicUsize)).store(room, Release);
            guard.store(i32::MIN, Release);
        }
    }
    for jump in [rules.collision, rules.atomic] {
        if jump != 0 {
            // SAFETY: always take the short branch that skips the collision pool
            // or takes a block from the backing allocator with the pool count unchanged.
            unsafe { crate::net::patch_code(base + jump as usize, &[0xeb]) };
        }
    }
    let [make, end, size] = rules.sound.map(|n| n as usize);
    if make != 0 {
        SOUND_SIZE.store(size, Relaxed);
        // SAFETY: two calls of the host image, before there is any sound.
        unsafe {
            let hook = make_sound as *const () as usize;
            crate::frame::redirect_call(base, base + make, hook, &MAKE_SOUND);
            let hook = end_sound as *const () as usize;
            crate::frame::redirect_call(base, base + end, hook, &END_SOUND);
        }
    }
}

/// Nothing is ever taken from such a pool, but its addresses stay reserved: by them the engine tells
/// what belongs to a pool from what it has to free.
fn reserve(size: usize) -> usize {
    // SAFETY: new addresses.
    unsafe { VirtualAlloc(std::ptr::null(), size, MEM_RESERVE, PAGE_READWRITE) as usize }
}

/// The head of a pool in what `reserve` gave: how many had a use, more than there are, and the last
/// that came back, none.
unsafe fn full(head: usize) -> bool {
    // SAFETY: the caller's own addresses.
    unsafe {
        if VirtualAlloc(head as _, 12, MEM_COMMIT, PAGE_READWRITE).is_null() {
            return false;
        }
        (head as *mut [u32; 3]).write([1 << 30, 0, u32::MAX]);
    }
    true
}

/// The engine's name for the pool, two words, and the pool.
type Sound = *mut [usize; 3];
type OfSound = unsafe extern "C-unwind" fn(Sound) -> Sound;

/// It has eight lists one behind the other. In a new one only their heads aren't zero.
unsafe extern "C-unwind" fn make_sound(at: Sound) -> Sound {
    // SAFETY: the engine's own functions and a pool that nobody else knows yet.
    unsafe {
        std::mem::transmute::<usize, OfSound>(MAKE_SOUND.load(Relaxed))(at);
        let size = SOUND_SIZE.load(Relaxed);
        let made = std::slice::from_raw_parts((*at)[2] as *const u64, size / 8);
        let room = reserve(size);
        let mut heads = (1..made.len()).filter(|&i| made[i] == u64::from(u32::MAX));
        if room != 0 && heads.all(|i| full(room + 8 * (i - 1))) {
            std::mem::transmute::<usize, OfSound>(END_SOUND.load(Relaxed))(at);
            (*at)[2] = room;
            SOUND.store(room, Relaxed);
        }
    }
    at
}

unsafe extern "C-unwind" fn end_sound(at: Sound) -> Sound {
    // SAFETY: the pool is what `make_sound` or the engine left there.
    unsafe {
        if (*at)[2] == SOUND.load(Relaxed) {
            VirtualFree((*at)[2] as _, 0, MEM_RELEASE);
            return at;
        }
        std::mem::transmute::<usize, OfSound>(END_SOUND.load(Relaxed))(at)
    }
}

unsafe extern "C-unwind" fn make_settings(owner: *mut usize, a: usize, b: usize) -> *mut usize {
    type Make = unsafe extern "C-unwind" fn(*mut usize, usize, usize) -> *mut usize;
    // SAFETY: the engine's own call.
    unsafe {
        std::mem::transmute::<usize, Make>(MAKE_SETTINGS.load(Relaxed))(owner, a, b);
        SETTINGS.store(*owner, Release);
    }
    owner
}

/// Studio's settings come as one text of 1.7 MB. The engine reads it once, before it opens a window,
/// and keeps it to its end. An engine at rest gives it back.
pub fn read_settings() {
    if SETTINGS.load(Relaxed) != 0 {
        // Studio ends the owner in this thread after its event loop.
        let _ = crate::qt::on_main(free_settings);
    }
}

/// Studio is about to leave its event loop.
pub fn leave_settings() {
    SETTINGS.store(0, Relaxed);
}

fn free_settings() {
    let owner = SETTINGS.swap(0, AcqRel);
    if owner == 0 {
        return;
    }
    // SAFETY: the owner lives as long as the event loop, and nobody else has the text: a `std::string`
    // behind its vftable, whose block begins at the word before a large one.
    unsafe {
        let [text, control] = *((owner + TEXT[0].load(Relaxed)) as *const [usize; 2]);
        let text = text as *mut [usize; 5];
        let [class, at, .., room] = *text;
        if class == TEXT[1].load(Relaxed)
            && *((control + 8) as *const u32) == 1
            && room > 0xffff
            && let Ok(free) =
                crate::qt::bind_dyn::<unsafe extern "C" fn(usize)>("mimalloc.dll", "mi_free")
        {
            let block = *(at as *const usize).sub(1);
            *text = [class, 0, 0, 0, 15];
            free(block);
        }
    }
}
