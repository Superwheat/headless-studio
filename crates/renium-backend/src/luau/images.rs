//! `IsLoaded` without a window. The engine loads an image when it draws it, so a script that waits for
//! one would wait for ever. One on the screen is downloaded instead, and loaded when it is there. A
//! renderer would take half a second in which the game stands still, and 290 MB.
use super::*;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

struct Image {
    edit: bool,
    loaded: bool,
    changed: bool,
}

/// By the address the engine asks with. A visible image tells us when it changes or goes away.
static IMAGES: Mutex<BTreeMap<usize, Image>> = Mutex::new(BTreeMap::new());
/// One that never comes into view may be destroyed without us ever finding its Instance.
static ASKED: Mutex<BTreeMap<usize, (Instant, bool)>> = Mutex::new(BTreeMap::new());

// The next render step can be the last. Remember what Studio has actually
// drawn before it releases the textures, even if nobody asked yet.
static RECORD: AtomicUsize = AtomicUsize::new(0);
pub(crate) fn record() {
    let vm = FOCUS.load(Acquire);
    RECORD.store(if vm == 0 { EDIT_VM.load(Relaxed) } else { vm }, Relaxed);
}

/// A texture still on the graphics card can belong to the previous image. After a capture the
/// renderer may not draw again, so the script's answer takes precedence once we have it.
pub(crate) fn loaded(image: usize, drawn: bool, recording: bool) -> bool {
    let images = IMAGES.lock().unwrap();
    let cached = images.get(&image);
    // Our own read only registers new textures. Never start a download for it.
    if recording && (!drawn || cached.is_some()) {
        return false;
    }
    if let Some(i) = cached
        && !i.changed
    {
        return i.loaded;
    }
    // A world image seen before can lose its texture while hidden. Waiting for
    // a texture to appear again would keep reporting the old one if it was cleared.
    let seen = drawn || cached.is_some();
    ASKED.lock().unwrap().insert(image, (Instant::now(), seen));
    cached.map_or(drawn, |i| i.loaded)
}

pub(super) fn test_over() {
    IMAGES.lock().unwrap().retain(|_, i| i.edit);
}

pub(super) fn clear() {
    IMAGES.lock().unwrap().clear();
    ASKED.lock().unwrap().clear();
}

/// The first argument, an `ImageLabel` or `ImageButton`, as the engine asks for it: by the image in it.
fn asked_as(l: L) -> [usize; 2] {
    // SAFETY: an Instance userdata holds its shared_ptr.
    let instance = unsafe { *((api().topointer)(l, 1) as *const usize) };
    crate::headless::images().map(|at| instance + at as usize)
}

unsafe extern "C-unwind" fn asked(l: L) -> c_int {
    let pending = ASKED.lock().unwrap();
    let Some(&(_, seen)) = asked_as(l).into_iter().find_map(|at| pending.get(&at)) else {
        return 0;
    };
    unsafe { (api().pushboolean)(l, seen.into()) };
    1
}

unsafe extern "C-unwind" fn done(l: L) -> c_int {
    let update = S(l).top() == 2;
    let mut images = IMAGES.lock().unwrap();
    if update && S(l).kind(2) == T_NIL {
        // Keep reporting the old texture until the next read in view.
        for at in asked_as(l) {
            if let Some(i) = images.get_mut(&at) {
                i.changed = true;
            }
        }
        return 0;
    }
    let mut pending = ASKED.lock().unwrap();
    let mut watched = false;
    for at in asked_as(l) {
        let known = images.remove(&at).is_some();
        watched |= known;
        if (pending.remove(&at).is_some() || known) && update {
            let edit = edit_vm(l);
            let loaded = unsafe { (api().toboolean)(l, 2) != 0 };
            images.insert(
                at,
                Image {
                    edit,
                    loaded,
                    changed: false,
                },
            );
        }
    }
    unsafe { (api().pushboolean)(l, watched.into()) };
    1
}

unsafe extern "C-unwind" fn draw(_: L) -> c_int {
    crate::headless::ask();
    0
}

/// In a listener of `Heartbeat`. An image that is not in the place yet is looked for as long as a script
/// asks. In Solo the server can show its own plugin panels.
pub(super) fn load(l: L) {
    static NEXT: [Mutex<Option<Instant>>; 3] = [const { Mutex::new(None) }; 3];
    let now = Instant::now();
    let long = Duration::from_millis(200);
    let remember = RECORD
        .compare_exchange(global_of(l), 0, Relaxed, Relaxed)
        .is_ok();
    if !remember && ASKED.lock().unwrap().is_empty() {
        return;
    }
    let slot = play_slot(l).unwrap_or(2);
    let panels_only = slot == 0 && PLAY_VMS[1].load(Relaxed) != 0;
    let mut next = NEXT[slot].lock().unwrap();
    if !remember && (next.is_some_and(|next| now < next) || panels_only && !server_focused()) {
        return;
    }
    *next = Some(now + long);
    drop(next);
    {
        let mut pending = ASKED.lock().unwrap();
        pending.retain(|_, (at, _)| *at + 2 * long >= now);
        if !remember && pending.is_empty() {
            return;
        }
    }
    let look = |t| {
        compiled(S(t), include_str!("images.luau"));
        for f in [asked, done, draw] {
            unsafe { (api().pushcclosurek)(t, f, c"renium".as_ptr(), 0, std::ptr::null()) };
        }
        unsafe {
            (api().pushboolean)(t, panels_only.into());
            (api().pushboolean)(t, remember.into());
            (api().call)(t, 5, 0);
        }
    };
    if let Err(e) = crate::headless::with_images(|| run(l, look)) {
        line(format_args!("luau: images not looked for: {e}"));
    }
}
