//! Models whose streaming changed stay in memory until Studio has looked at them.
//!
//! When the streaming mode of a model in the world changes, `InstanceObjectManager` notes the model's
//! address and looks at it in its next step, if it is still in the world. Studio takes a model off that
//! list when the model itself leaves the world, but not when one around it does. So a model within
//! another could be freed before the step, which then read freed memory. A player gets there when the
//! change and the end of the outer model come together, most often while it receives the world.
use crate::forget::{Strong, count_of, lock_weak};
use crate::frame;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// `(manager, model, told)`: notes a model. There are two lists; the newer one takes no third argument.
type Note = unsafe extern "C-unwind" fn(usize, usize, usize);
/// `(manager, 1)` destroys it and `(manager, times)` is its step.
type Method = unsafe extern "C-unwind" fn(usize, usize) -> usize;

static NOTE: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static METHODS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
/// The models noted since each manager's last step.
static NOTED: Mutex<Vec<(usize, Strong)>> = Mutex::new(Vec::new());

pub fn install(base: usize, [methods, notes @ ..]: [u32; 5]) {
    if methods == 0 {
        return;
    }
    let [older, prologue, newer, newer_prologue] = notes.map(|n| n as usize);
    let ours = [
        method::<0> as Method as usize,
        method::<1> as Method as usize,
    ];
    // SAFETY: two functions of the mapped host image with their prologues, and two slots, per the manifest.
    unsafe {
        let hook = note::<0> as Note as usize;
        frame::detour(base + older, prologue, hook, &NOTE[0]);
        let hook = note::<1> as Note as usize;
        frame::detour(base + newer, newer_prologue, hook, &NOTE[1]);
        frame::replace_slots(base + methods as usize, ours, &METHODS);
    }
}

unsafe extern "C-unwind" fn note<const N: usize>(manager: usize, model: usize, told: usize) {
    // SAFETY: the engine's own function and arguments. The caller has the model.
    unsafe {
        if model != 0
            && let Some(held) = lock_weak(count_of(model))
        {
            NOTED.lock().unwrap().push((manager, held));
        }
        std::mem::transmute::<usize, Note>(NOTE[N].load(Relaxed))(manager, model, told);
    }
}

unsafe extern "C-unwind" fn method<const N: usize>(manager: usize, argument: usize) -> usize {
    let noted: Vec<_> = (NOTED.lock().unwrap())
        .extract_if(.., |n| n.0 == manager)
        .collect();
    // SAFETY: the engine's own function and arguments.
    let method = unsafe { std::mem::transmute::<usize, Method>(METHODS[N].load(Relaxed)) };
    if N == 0 {
        // The models go first, as they do in Studio.
        drop(noted);
        return unsafe { method(manager, argument) };
    }
    let result = unsafe { method(manager, argument) };
    drop(noted);
    result
}
