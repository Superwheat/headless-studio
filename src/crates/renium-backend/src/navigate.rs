//! What a gamepad's stick or the arrow keys select next in an interface, and whether a modal button
//! shows, which frees a locked mouse. To compare the objects Studio gets their layouts, which scripts
//! hear of. One may take out or destroy any of the objects, while Studio goes on with bare pointers and
//! takes for granted that each still has a screen above it. So scripts hear of what changes meanwhile
//! once the object is found (`spare::told_later`).
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering::Acquire};

type Search = unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize) -> usize;

static OWN: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];
static JUMP: AtomicUsize = AtomicUsize::new(0);
thread_local!(static SEARCHES: Cell<usize> = const { Cell::new(0) });

/// Whether this thread looks for the next object. No script runs then, so it stays on its fiber.
pub fn searching() -> bool {
    SEARCHES.get() != 0
}

/// Before Studio makes anything of a place.
pub fn install(base: usize) {
    let at = crate::fixed::at;
    let searches: [(usize, usize, Search); 5] = [
        // From one object in a direction.
        (0x59e2340, 21, search::<0>),
        // The first of all, the first in a container, and the nearest to one that has gone.
        (0x59dbce0, 16, search::<1>),
        (0x651c990, 15, search::<2>),
        (0x59d8500, 17, search::<3>),
        // Whether a modal button shows, in each frame while the mouse is locked.
        (0x65531f0, 15, search::<4>),
    ];
    for ((search, n, hook), own) in searches.into_iter().zip(&OWN) {
        if let Some((at, n)) = crate::fixed::start(search, n) {
            // SAFETY: whole instructions at the start of a function that nobody runs yet.
            unsafe { crate::frame::detour(at, n, hook as usize, own) }
        }
    }
    if !crate::fixed::has(0x6606edb) {
        return;
    }
    let jump = jump_and_stop as *const () as usize;
    // SAFETY: a call that nobody runs yet, whose loop counts in r12.
    unsafe { crate::frame::redirect_call(base, at(0x6606edb), jump, &JUMP) }
}

/// A UIPageLayout goes through its pages for the one with the object that was selected, and jumps
/// there. Scripts hear of that and may change the list, through which Studio went on. No other page
/// can have the object, so the one it jumps to is the last it looks at.
#[unsafe(naked)]
unsafe extern "C" fn jump_and_stop() {
    std::arch::naked_asm!("mov r12d, 1", "jmp qword ptr [rip + {jump}]", jump = sym JUMP)
}

/// The searches take up to five arguments. One that takes fewer leaves the others alone.
unsafe extern "C-unwind" fn search<const N: usize>(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
    e: usize,
) -> usize {
    struct Searching;
    impl Drop for Searching {
        fn drop(&mut self) {
            SEARCHES.set(SEARCHES.get() - 1);
        }
    }
    SEARCHES.set(SEARCHES.get() + 1);
    let _searching = Searching;
    // SAFETY: Studio's own function and arguments.
    unsafe { std::mem::transmute::<usize, Search>(OWN[N].load(Acquire))(a, b, c, d, e) }
}
