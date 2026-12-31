//! Build collision shapes beside the test load. Only queue records Studio
//! built successfully in Edit and actually interned in this server or player.
use super::{AtomicUsize, HULLS, HashMap, MIN, Mutex};
use std::collections::hash_map::Entry;
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::mpsc::{Sender, channel};

pub(super) const ACCEPTED: usize = 1 << 63;
type Key = (usize, usize);
type Build = unsafe extern "C-unwind" fn(*mut Hull, *const [usize; 4]) -> *mut Hull;
static BUILD: AtomicUsize = AtomicUsize::new(0);
static FREE: AtomicUsize = AtomicUsize::new(0);

#[repr(C)]
struct Hull {
    shape: usize,
    // Bounds, inertia, centre and mass, including trailing padding.
    metrics: [std::mem::MaybeUninit<u8>; 80],
}

impl Drop for Hull {
    fn drop(&mut self) {
        // SAFETY: Studio's destructor for a completed shape it never took.
        let free: unsafe extern "C-unwind" fn(*mut Hull) =
            unsafe { std::mem::transmute(FREE.load(Acquire)) };
        unsafe { free(self) }
    }
}

struct Loading {
    send: Sender<Key>,
    shapes: HashMap<Key, Option<Hull>>,
}
static LOADING: Mutex<Option<Loading>> = Mutex::new(None);

pub(super) fn install(base: usize, call: usize, release: usize) {
    // SAFETY: the checked shape cache miss, before any place opens.
    if crate::speed::Speed::TestHulls.on()
        && (!crate::fixed::known()
            || unsafe { *(call as *const [u8; 5]) } == [0xe8, 0x52, 0x6b, 3, 0])
    {
        FREE.store(release, Release);
        unsafe { crate::frame::redirect_call(base, call, build as Build as usize, &BUILD) };
    }
}

unsafe extern "C-unwind" fn build(out: *mut Hull, text: *const [usize; 4]) -> *mut Hull {
    // SAFETY: Studio's MSVC string. Only a long one has a pointer.
    let make: Build = unsafe { std::mem::transmute(BUILD.load(Acquire)) };
    let len = unsafe { (*text)[2] };
    if len < MIN {
        return unsafe { make(out, text) };
    }
    let at = unsafe { (*text)[0] };
    if crate::qt::test_process() {
        // Never wait. Removing a pending entry cancels the worker's result.
        let hit = LOADING
            .lock()
            .unwrap()
            .as_mut()
            .and_then(|l| l.shapes.remove(&(at, len)));
        if let Some(Some(hull)) = hit {
            // SAFETY: the same immutable bytes. Move the sole owning pointer
            // and all inline data into the caller's uninitialized output.
            unsafe { out.write(hull) };
            return out;
        }
        return unsafe { make(out, text) };
    }

    let result = unsafe { make(out, text) };
    if unsafe { (*out).shape != 0 } {
        confirm(&HULLS.lock().unwrap(), at, len);
    }
    result
}

pub(super) fn confirm(edit: &super::Packs, at: usize, len: usize) {
    if edit.containing(at).is_some() {
        // SAFETY: a mapped string points just past its record header. Only
        // Edit owns a writable view. Its length includes the trailing zero.
        let size = unsafe { &*((at - 16) as *const AtomicUsize) };
        let _ = size.compare_exchange(len + 1, (len + 1) | ACCEPTED, Release, Relaxed);
    }
}

pub(super) fn queue(at: usize, stored: usize) {
    // SAFETY: store just acquired a reference to this exact record.
    if unsafe { &*((at - 16) as *const AtomicUsize) }.load(Acquire) & ACCEPTED == 0 {
        return;
    }
    let key = (at, stored - 1);
    let mut guard = LOADING.lock().unwrap();
    if let Some(load) = guard.as_mut()
        && let Entry::Vacant(slot) = load.shapes.entry(key)
    {
        slot.insert(None);
        let _ = load.send.send(key);
    }
}

pub(super) fn prepare() -> impl FnOnce() {
    let (send, rx) = channel();
    let mut h = HULLS.lock().unwrap();
    let mut pins = Vec::new();
    if !h.incoming.is_empty() && BUILD.load(Acquire) != 0 {
        // The worker can finish its last shape after settled() drops the index.
        for b in &mut h.blocks {
            b.refs += 1;
            pins.push(b.base);
        }
        *LOADING.lock().unwrap() = Some(Loading {
            send,
            shapes: HashMap::new(),
        });
    }
    move || {
        for key @ (at, len) in rx {
            if !LOADING
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|l| l.shapes.contains_key(&key))
            {
                continue;
            }
            // SAFETY: the pinned, byte-compared string as in move_text.
            // Studio only reads its pointer and length. It may throw.
            let make: Build = unsafe { std::mem::transmute(BUILD.load(Acquire)) };
            let mut raw = std::mem::MaybeUninit::<Hull>::uninit();
            let input = [at, 0, len, len];
            let ok = unsafe {
                crate::task::completes(|| {
                    make(raw.as_mut_ptr(), &input);
                })
            };
            if !ok || unsafe { (*raw.as_ptr()).shape == 0 } {
                continue;
            }
            // SAFETY: the constructor completed. Destroy outside the lock if late.
            let hull = unsafe { raw.assume_init() };
            let mut guard = LOADING.lock().unwrap();
            let Some(load) = guard.as_mut() else { break };
            if let Some(slot) = load.shapes.get_mut(&key) {
                *slot = Some(hull);
            }
        }
        let mut h = HULLS.lock().unwrap();
        for at in pins {
            h.release(at);
        }
    }
}

pub(super) fn loaded() {
    // Close the queue and free unused shapes without holding the lock.
    let _unused = LOADING.lock().unwrap().take();
}
