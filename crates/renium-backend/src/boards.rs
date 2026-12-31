//! Scaled text on a BillboardGui. Studio fits it without rounding the size of its letters, but the text
//! hears of that only as Studio draws it, and again when it is drawn elsewhere. So a scaled text that
//! somebody measures is noted, and the first frame in which Studio would draw it fits it that way. For
//! those that nobody has measured yet the frames look through the billboards.
use crate::forget::{count_of, expired, hold_weak, lock_weak, release_weak};
use std::collections::HashMap;
use std::mem::transmute;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// See `Headless::boards` in renium-prep, without the calls; the first five and the last three with the
/// image's address.
static RULES: OnceLock<[usize; 18]> = OnceLock::new();
static SIZE: AtomicUsize = AtomicUsize::new(0);

/// The texts that no frame has fitted yet, by what counts them, held weakly: each with its layout and
/// its place.
static NOTED: Mutex<Option<HashMap<usize, [usize; 3]>>> = Mutex::new(None);

/// Where a text as it is laid out knows that it is scaled, that nothing is rounded, and that it has
/// to be fitted again.
const SCALED: usize = 0x326;
pub(crate) const SMOOTH: usize = 0x327;
const STALE: usize = 0x333;
/// Where the part of an object that measures its text has the layout.
const LAYOUT: usize = 0x50;
/// Where an interface object has the part that is drawn, whose method tells if a room shows it.
const DRAWN: usize = 0xb8;
const SHOWS: usize = 4;

type Get = extern "C-unwind" fn(usize) -> usize;

pub(crate) fn install(base: usize, [label, button, input, rules @ ..]: [u32; 21]) {
    if label == 0 {
        return;
    }
    let mut n = 0;
    let _ = RULES.set(rules.map(|r| {
        n += 1;
        r as usize + if n <= 5 || n > 15 { base } else { 0 }
    }));
    for (call, hook) in [
        (label, size::<0> as *const () as usize),
        (button, size::<1> as *const () as usize),
        (input, size::<2> as *const () as usize),
    ] {
        // SAFETY: calls of the mapped host image, per the manifest, which have not run.
        unsafe { crate::frame::redirect_call(base, base + call as usize, hook, &SIZE) };
    }
}

unsafe fn is(at: usize) -> bool {
    // SAFETY: the caller knows the field.
    unsafe { *(at as *const u8) != 0 }
}

/// If `gui` is enabled, as far as is known.
///
/// # Safety
/// `gui` is an interface in a locked place.
pub(crate) unsafe fn enabled(gui: usize) -> bool {
    // SAFETY: the caller's word.
    RULES
        .get()
        .is_none_or(|rules| unsafe { is(gui + rules[5]) })
}

/// How big the text at `layout` is. The `KIND` of object has it: a label, a button or a box.
unsafe extern "C-unwind" fn size<const KIND: usize>(layout: usize, out: usize) -> usize {
    // SAFETY: the engine's own call for a live text in its locked place, as it begins to measure it.
    unsafe {
        let &[interface, board, .., a, b, c, _, _, _, _] = RULES.get().unwrap();
        if is(layout + SCALED) {
            let text = layout - LAYOUT - [a, b, c][KIND];
            let gui = transmute::<usize, Get>(interface)(text);
            let count = count_of(text);
            if gui != 0
                && count != 0
                && is(layout + SMOOTH) != (*(gui as *const usize) == board)
                && let mut noted = NOTED.lock().unwrap()
                && let noted = noted.get_or_insert_default()
                && !noted.contains_key(&count)
            {
                hold_weak(count);
                noted.insert(count, [text, layout, crate::forget::root(text)]);
            }
        }
        transmute::<usize, extern "C-unwind" fn(usize, usize) -> usize>(SIZE.load(Relaxed))(
            layout, out,
        )
    }
}

/// If Studio would draw `text` on a billboard now. `None` where it would not draw it.
unsafe fn on_board(text: usize) -> Option<bool> {
    let &[
        interface,
        board,
        visible,
        place,
        player,
        enabled,
        shown,
        hidden,
        room,
        players,
        hides,
        _,
        _,
        _,
        tree,
        ..,
    ] = RULES.get()?;
    // SAFETY: a live object in its locked place, the engine's own functions, and the fields that a
    // billboard asks for before it is drawn.
    unsafe {
        let get = |f: usize, of: usize| transmute::<usize, Get>(f)(of);
        let gui = get(interface, text);
        if gui == 0 || !is(gui + enabled) || get(visible, text) as u8 == 0 {
            return None;
        }
        if *(gui as *const usize) != board {
            return Some(false);
        }
        let part = text + DRAWN;
        let shows = *(*(part as *const *const usize)).add(SHOWS);
        let shows: extern "C-unwind" fn(usize, usize) -> bool = transmute(shows);
        let field = |at: usize| *((gui + at) as *const usize);
        let from = field(hides);
        if from != 0 {
            // A character can leave the place between measuring its name and drawing it.
            let place = get(place, gui);
            if place == 0 || from == get(player, place + players) {
                return None;
            }
        }
        // The tree in which a script finds what is at a point has found objects without a width, too.
        let found = || {
            let found = match field(tree) {
                0 => 0,
                tree => *(tree as *const usize),
            };
            found != 0 && {
                let (first, n) = (*(found as *const usize), *((found + 8) as *const u32));
                (0..n as usize).any(|i| *((first + i * 24) as *const usize) == text)
            }
        };
        (is(gui + shown) && field(hidden) == 0 && (shows(part, gui + room) || found()))
            .then_some(true)
    }
}

/// Fits the text at `layout` as it is drawn on a billboard, or elsewhere.
unsafe fn fit(place: usize, layout: usize, board: bool) {
    // SAFETY: the layout of a live text in the locked place.
    unsafe {
        *((layout + SMOOTH) as *mut bool) = board;
        *((layout + STALE) as *mut bool) = true;
        crate::slides::fit(place, layout);
    }
}

/// How many billboards a frame looks through, in turn.
const LOOKS: usize = 32;
static NEXT: AtomicUsize = AtomicUsize::new(0);

/// Fits the texts on billboards of `data_model` that nobody has measured yet, where Studio draws them.
/// The billboards are given by the part that is drawn, and an object has what is in it at `children`.
///
/// # Safety
/// The objects are in a place that is locked, by this thread or by the job that waits for it.
pub(crate) unsafe fn look(data_model: usize, mut boards: Vec<usize>, children: usize) {
    let Some(
        &[
            _,
            _,
            _,
            _,
            _,
            enabled,
            shown,
            ..,
            a,
            b,
            c,
            _,
            label,
            button,
            input,
        ],
    ) = RULES.get()
    else {
        return;
    };
    let word = |at: usize| unsafe { *(at as *const usize) };
    // SAFETY: live objects of the locked place, and what they hold.
    unsafe {
        boards.retain(|part| is(part - DRAWN + enabled) && is(part - DRAWN + shown));
        let next = NEXT.fetch_add(LOOKS, Relaxed);
        for i in 0..boards.len().min(LOOKS) {
            let mut inside = vec![boards[next.wrapping_add(i) % boards.len()] - DRAWN];
            while let Some(held) = inside.pop().map(|object| word(object + children)) {
                if held == 0 {
                    continue;
                }
                for object in (word(held)..word(held + 8)).step_by(16).map(word) {
                    if object == 0 {
                        continue;
                    }
                    let kind = [label, button, input]
                        .iter()
                        .position(|&k| word(object) == k);
                    if let Some(kind) = kind {
                        let layout = object + [a, b, c][kind] + LAYOUT;
                        if is(layout + SCALED)
                            && !is(layout + SMOOTH)
                            && on_board(object) == Some(true)
                        {
                            fit(data_model + crate::luau::instance(), layout, true);
                        }
                    }
                    inside.push(object);
                }
            }
        }
    }
}

/// A frame of `data_model`, where Studio's view prepares it. One that is drawn leaves only the texts here
/// that it did not show.
///
/// # Safety
/// `data_model` is locked, by this thread or by the job that waits for it.
pub(crate) unsafe fn frame(data_model: usize) {
    let place = data_model + crate::luau::instance();
    let Some(mut noted) = NOTED.lock().unwrap().take_if(|n| !n.is_empty()) else {
        return;
    };
    noted.retain(|&count, &mut [text, layout, of]| {
        // SAFETY: the weak reference is ours until it is let go of here. The place of a text that is
        // held is locked.
        unsafe {
            let done = if of != place {
                expired(count)
            } else if let Some(_held) = lock_weak(count) {
                on_board(text).is_some_and(|board| {
                    if is(layout + SCALED) && is(layout + SMOOTH) != board {
                        fit(place, layout, board);
                    }
                    true
                })
            } else {
                true
            };
            if done {
                release_weak(count);
            }
            !done
        }
    });
    // Another place may have noted more meanwhile.
    let mut now = NOTED.lock().unwrap();
    for (count, text) in now.take().into_iter().flatten() {
        if noted.insert(count, text).is_some() {
            // SAFETY: both had a weak reference.
            unsafe { release_weak(count) };
        }
    }
    *now = Some(noted);
}
