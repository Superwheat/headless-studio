//! What is at a point of the screen. A ScreenGui finds that in a tree of its objects, which Studio
//! brings up to date in every frame it draws, and before a click. `GetGuiObjectsAtPosition` relies on
//! the frames: without them it would never find what was made, moved or resized after the first
//! question. So where nothing is drawn, a frame does that for the ScreenGuis that scripts ask, if Studio
//! would draw them. The others find nothing: a player's on a server, or one that isn't enabled.
use crate::forget::{Strong, count_of, expired, hold_weak, lock_weak, release_weak};
use crate::luau::Defer;
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

type Tree = unsafe extern "C-unwind" fn(usize);

/// Makes the tree where there is none yet, of what the last update found.
static MAKE: AtomicUsize = AtomicUsize::new(0);
static UPDATE: AtomicUsize = AtomicUsize::new(0);
/// The vftable of a ScreenGui.
static SCREEN: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// How many updates this thread is in. One moves objects, and scripts may hear of that at once.
    static UPDATES: Cell<u32> = const { Cell::new(0) };
}

struct Asked {
    /// What counts the ScreenGui, held weakly.
    count: usize,
    /// The DataModel it is in, whose lock also guards the tree.
    place: usize,
    /// It is forgotten after so many frames without a question.
    frames: u32,
}

/// Some ten seconds.
const FRAMES: u32 = 600;

static ASKED: Mutex<Option<HashMap<usize, Asked>>> = Mutex::new(None);

/// See `Headless::gui_tree` in renium-prep.
pub(crate) fn install(base: usize, [start, n, calls @ ..]: [u32; 4], screen: u32) {
    if start == 0 {
        return;
    }
    if screen != 0 {
        SCREEN.store(base + screen as usize, Relaxed);
    }
    let (start, hook) = (base + start as usize, update as *const () as usize);
    // SAFETY: a function and calls of the mapped host image, per the manifest, none of which has run.
    unsafe {
        crate::frame::detour(start, n as usize, hook, &UPDATE);
        for call in calls {
            let hook = asked as *const () as usize;
            crate::frame::redirect_call(base, base + call as usize, hook, &MAKE);
        }
    }
}

unsafe extern "C-unwind" fn update(gui: usize) {
    UPDATES.set(UPDATES.get() + 1);
    let _end = Defer(|| UPDATES.set(UPDATES.get() - 1));
    // SAFETY: the engine's own function, for a live ScreenGui whose place is locked.
    unsafe { std::mem::transmute::<usize, Tree>(UPDATE.load(Relaxed))(gui) };
}

/// If Studio would draw `gui`, which is in a place whose interfaces are drawn in `holders`. Other kinds
/// than a ScreenGui are drawn elsewhere.
unsafe fn drawn(gui: usize, holders: &Option<(Vec<usize>, bool)>) -> bool {
    // SAFETY: a live interface whose place is locked.
    unsafe {
        *(gui as *const usize) != SCREEN.load(Relaxed)
            || (holders.as_ref()).is_none_or(|(all, _)| {
                crate::boards::enabled(gui) && crate::forget::within(gui, all)
            })
    }
}

/// A script asks `gui`, with its place locked. In Studio it hears how things were in the last frame.
unsafe extern "C-unwind" fn asked(gui: usize) {
    // SAFETY: as above. An update inside another one would take away the list that one goes through.
    unsafe {
        if first_question(gui) && UPDATES.get() == 0 {
            let data_model = crate::forget::root(gui) - crate::luau::instance();
            if crate::headless::on_screen(data_model)
                && drawn(gui, &crate::surfaces::holders(data_model))
            {
                update(gui);
            }
        }
        std::mem::transmute::<usize, Tree>(MAKE.load(Relaxed))(gui);
    }
}

unsafe fn first_question(gui: usize) -> bool {
    // SAFETY: a live ScreenGui whose place is locked.
    let count = unsafe { count_of(gui) };
    if count == 0 {
        return false;
    }
    let mut asked = ASKED.lock().unwrap();
    let asked = asked.get_or_insert_default();
    if let Some(known) = asked.get_mut(&gui)
        && known.count == count
    {
        known.frames = FRAMES;
        return false;
    }
    // SAFETY: as above.
    let place = unsafe {
        hold_weak(count);
        crate::forget::root(gui)
    };
    let frames = FRAMES;
    let gone = asked.insert(
        gui,
        Asked {
            count,
            place,
            frames,
        },
    );
    if let Some(gone) = gone {
        // SAFETY: the weak reference to the one that had this address before.
        unsafe { release_weak(gone.count) };
    }
    true
}

/// A frame of `data_model` that nobody draws, where Studio's view would prepare it.
///
/// # Safety
/// `data_model` is locked, by this thread or by the job that waits for it.
pub(crate) unsafe fn frame(data_model: usize) {
    let place = data_model + crate::luau::instance();
    let mut now: Vec<(usize, Strong)> = Vec::new();
    if let Some(asked) = ASKED.lock().unwrap().as_mut() {
        asked.retain(|&gui, a| {
            // SAFETY: the weak reference is ours until it is let go of here.
            unsafe {
                let mut keep = !expired(a.count);
                if keep && a.place == place {
                    a.frames -= 1;
                    keep = a.frames != 0;
                    now.extend(lock_weak(a.count).map(|held| (gui, held)));
                }
                if !keep {
                    release_weak(a.count);
                }
                keep
            }
        });
    }
    if !now.is_empty() {
        // SAFETY: the locked place.
        let holders = unsafe { crate::surfaces::holders(data_model) };
        // SAFETY: held, and in that place.
        now.retain(|&(gui, _)| unsafe { drawn(gui, &holders) });
        let work = || {
            for (gui, _held) in now {
                // SAFETY: held, and in the locked place.
                unsafe { update(gui) };
            }
        };
        // SAFETY: as Studio's view does it in this place.
        unsafe { crate::headless::borrowed(data_model, work) };
    }
}
