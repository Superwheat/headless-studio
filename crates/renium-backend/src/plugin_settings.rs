//! A plugin that saves many settings at once.
//!
//! Studio's store of plugin settings queues up to 32 values to write. Their writer tells the
//! person's other Studios of each, in the UI context, so it needs the main thread. A script that
//! saves while the queue is full waits for room and keeps its DataModel locked. When the main
//! thread wants that lock then, each of the three waits for the next, and Studio never goes on.
//! Here the queue always has room.
use crate::frame;
use std::sync::atomic::{AtomicUsize, Ordering::*};

/// `(store, queue, its name, room)`: makes the store's queue.
type Queue = unsafe extern "C-unwind" fn(usize, usize, usize, usize) -> usize;

static QUEUE: AtomicUsize = AtomicUsize::new(0);

pub fn install(base: usize, [queue, prologue]: [u32; 2]) {
    if queue != 0 {
        let (at, hook) = (base + queue as usize, endless as Queue as usize);
        // SAFETY: prep found the function and its prologue or just the five-byte call
        // that creates the settings queue. The store comes later, with sign-in.
        unsafe {
            if prologue == 5 {
                frame::redirect_call(base, at, hook, &QUEUE);
            } else {
                frame::detour(at, prologue as usize, hook, &QUEUE);
            }
        }
    }
}

unsafe extern "C-unwind" fn endless(store: usize, queue: usize, name: usize, _: usize) -> usize {
    // SAFETY: the engine's own arguments. The queue takes its memory as values come.
    unsafe {
        std::mem::transmute::<usize, Queue>(QUEUE.load(Acquire))(store, queue, name, usize::MAX)
    }
}
