//! Studio asks Roblox for each picture as converted for the graphics card. Where Roblox has none to
//! give, since the picture is archived, belongs to somebody else or was never converted, it says so
//! at once. Studio takes any answer without a picture for a conversion under way: it waits two
//! seconds and then asks for the original, and the first picture of a place waited with it. After
//! such an answer it now asks for the original at once. After a lost connection the wait stays.
use crate::frame::redirect_call;
use std::collections::BTreeSet;
use std::ffi::{CStr, c_char};
use std::mem::transmute;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};

static PRIORITY: AtomicUsize = AtomicUsize::new(0);
static SORT: AtomicUsize = AtomicUsize::new(0);
/// Stack slots of the time to wait for and of whether the original is asked for, then the number of
/// a picture and the same number beside an answer.
static AT: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
/// The pictures that Roblox answered for good.
static ANSWERED: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());

pub fn install(base: usize, [queue, until, original, number, answer, numbered]: [u32; 6]) {
    if queue == 0 || !crate::speed::Speed::PictureRetry.on() {
        return;
    }
    for (at, offset) in AT.iter().zip([until, original, number, numbered]) {
        at.store(offset, Relaxed);
    }
    let at = |call: u32| base + call as usize;
    // SAFETY: preparation matched both calls. No picture is asked for yet.
    unsafe {
        redirect_call(base, at(answer), sort as *const () as usize, &SORT);
        redirect_call(base, at(queue), again as *const () as usize, &PRIORITY);
    }
}

/// Whether another request a little later would get the same answer. Network faults and whatever else
/// Studio doesn't know have the kind 1 too.
fn for_good(kind: u8, text: &[u8]) -> bool {
    let has = |part: &[u8]| text.windows(part.len()).any(|w| w == part);
    match kind {
        // Not approved, still being converted, not found.
        2..=4 => true,
        1 => has(b"is archived") || has(b"does not have permission"),
        _ => false,
    }
}

#[unsafe(naked)]
unsafe extern "C-unwind" fn sort() {
    std::arch::naked_asm!("mov r8, rsi", "jmp {answered}", answered = sym answered)
}

unsafe extern "C-unwind" fn answered(text: *const c_char, code: u32, asked: *const u8) -> u8 {
    type Sort = unsafe extern "C-unwind" fn(*const c_char, u32) -> u8;
    // SAFETY: the engine's own arguments, and what it reads the picture's number from next.
    unsafe {
        let kind = transmute::<usize, Sort>(SORT.load(Relaxed))(text, code);
        if for_good(kind, CStr::from_ptr(text).to_bytes()) {
            let number = asked.add(AT[3].load(Relaxed) as usize).cast::<u32>().read();
            ANSWERED.lock().unwrap().insert(number);
        }
        kind
    }
}

#[unsafe(naked)]
unsafe extern "C-unwind" fn again() {
    std::arch::naked_asm!("lea rdx, [rsp + 8]", "jmp {queued}", queued = sym queued)
}

unsafe extern "C-unwind" fn queued(picture: *const u8, stack: *mut u8) -> f32 {
    type Priority = unsafe extern "C-unwind" fn(*const u8) -> f32;
    let [until, original, number, _] = AT.each_ref().map(|at| at.load(Relaxed) as usize);
    // SAFETY: the picture and two locals of the caller, whose part of the stack begins there.
    unsafe {
        let number = picture.add(number).cast::<u32>().read();
        if ANSWERED.lock().unwrap().remove(&number) && *stack.add(original) != 0 {
            stack.add(until).cast::<f64>().write(0.0);
        }
        transmute::<usize, Priority>(PRIORITY.load(Relaxed))(picture)
    }
}

#[test]
fn only_an_answer_for_good_saves_the_wait() {
    for (kind, text) in [
        (1, "Requested asset is archived"),
        (1, "Requester does not have permission for Asset"),
        (2, "Asset is not approved for the requester"),
        (3, "Asset content representation is being generated"),
        (4, "Request asset was not found"),
    ] {
        assert!(for_good(kind, text.as_bytes()), "{text}");
    }
    for (kind, text) in [
        (1, "HTTP 429 (Too Many Requests)"),
        (1, "Request failed"),
        (1, ""),
        (5, "Temp read failed"),
        (6, "Timedout"),
        (8, "User is not authorized to access Asset"),
    ] {
        assert!(!for_good(kind, text.as_bytes()), "{text}");
    }
}
