//! The text of a box that somebody writes in. Studio tells the text how the box is turned and where
//! the cursor is only as it draws the box. Where the text is wider or higher than the box, it is also
//! moved then so that the cursor shows. A click looks for its letter in the text as it was drawn. So a
//! frame that nobody draws has Studio draw the box with the cursor on a canvas that only takes the
//! text and moves it the same way.
use crate::forget::{Strong, expired, hold_weak, lock_weak, release_weak};
use std::mem::transmute;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// See `Headless::slides` in renium-prep. Only newer engines also
/// move text laid out as a set, independently of the line layout.
struct Rules {
    steps: [usize; 14],
    set: Option<[usize; 8]>,
    measure: usize,
    indices: Option<[usize; 2]>,
}

static RULES: OnceLock<Rules> = OnceLock::new();
static FIND: AtomicUsize = AtomicUsize::new(0);
static SEEK: AtomicUsize = AtomicUsize::new(0);

/// The boxes with the cursor in the last frame, what counts each, held weakly, and their places. One
/// that has lost the cursor is drawn once more, which moves its text back.
static SLID: Mutex<Vec<[usize; 3]>> = Mutex::new(Vec::new());

/// The layout follows the part that measures the text.
const LAYOUT: usize = 0x50;
/// Where that has the place of the cursor, -1 without one, and how far it was moved.
const CURSOR: usize = 0x280;
const MOVED: usize = 0x294;
/// Where a DataModel has its services.
const SERVICES: usize = 0x240;

type Get = extern "C-unwind" fn(usize) -> usize;
type Two = extern "C-unwind" fn(usize, usize);
type Three = extern "C-unwind" fn(usize, usize, usize) -> usize;

/// What Studio draws on, as far as it looks into it for a text.
#[repr(C)]
struct Canvas {
    methods: *const usize,
    none: [usize; 63],
    /// What has the fonts and lays out texts.
    fonts: usize,
}

/// What Studio knows of the lines that it is about to draw, as far as it needs that to move them.
#[repr(C)]
struct Lines {
    unit: f32,
    high: f32,
    room: [f32; 4],
    at: [f32; 2],
    places: *mut [f32; 2],
    count: u32,
    most: u32,
    own: [[f32; 2]; 6],
    all: usize,
    letter: [u32; 2],
}

static METHODS: OnceLock<[usize; 128]> = OnceLock::new();

pub(crate) fn install(base: usize, rules: &[u32], measure: u32, indices: Option<[u32; 2]>) {
    if !matches!(rules.len(), 14 | 22) || rules.contains(&0) {
        return;
    }
    let mut steps = [0; 14];
    let last = rules.len() - 12;
    steps[..2].copy_from_slice(&rules[..2]);
    steps[2..].copy_from_slice(&rules[last..]);
    let set = <[u32; 8]>::try_from(&rules[2..last])
        .ok()
        .map(|set| set.map(|at| base + at as usize));
    let mut n = 0;
    let rules = steps.map(|r| {
        n += 1;
        r as usize + if n <= 9 { base } else { 0 }
    });
    let [.., find, _, _, seek, of_find, of_seek, takes, _, _] = rules;
    let mut methods = [nothing as *const () as usize; 128];
    methods[takes] = text as *const () as usize;
    let _ = METHODS.set(methods);
    // Older manifests only cover a TextBox with this part at 0x680.
    let measure = if measure == 0 { 0x680 } else { measure };
    let _ = RULES.set(Rules {
        steps: rules,
        set,
        measure: measure as usize,
        indices: indices.map(|pair| pair.map(|at| base + at as usize)),
    });
    // SAFETY: functions of the mapped host image, per the manifest, which have not run.
    unsafe {
        crate::frame::detour(find, of_find, self::find as *const () as usize, &FIND);
        crate::frame::detour(seek, of_seek, self::seek as *const () as usize, &SEEK);
    }
}

extern "C-unwind" fn nothing() -> usize {
    0
}

unsafe fn word(at: usize) -> usize {
    // SAFETY: the caller knows the field.
    unsafe { *(at as *const usize) }
}

unsafe fn method(object: usize, n: usize) -> usize {
    // SAFETY: an object of the engine with a vftable.
    unsafe { word(word(object) + n * 8) }
}

/// What has the fonts of the locked place that `object` is in.
unsafe fn fonts(rules: &Rules, object: usize) -> Option<usize> {
    let [there, get, _, tracker, ..] = rules.steps;
    // SAFETY: the engine's own functions and fields. Only a DataModel has a tracker.
    unsafe {
        if transmute::<usize, Get>(tracker)(object) == 0 {
            return None;
        }
        let place = crate::forget::root(object) - crate::luau::instance();
        let services = word(place + SERVICES) & !7;
        transmute::<usize, extern "C-unwind" fn(usize) -> bool>(there)(services)
            .then(|| word(transmute::<usize, Get>(get)(services) + 0x10))
    }
}

/// The size of the letters of the text at `layout`, for its room, in the locked place `place`.
pub(crate) unsafe fn fit(place: usize, layout: usize) {
    if let Some(rules) = RULES.get() {
        // SAFETY: the engine's own function for the layout of a live text.
        unsafe {
            if let Some(fonts) = fonts(rules, place) {
                let setter = word(fonts + 8);
                transmute::<usize, Two>(method(setter, 5))(setter, layout);
            }
        }
    }
}

/// The boxes with the cursor, one for the game, one for Studio's own interfaces and so on.
unsafe fn focused(rules: &Rules, place: usize) -> Vec<(usize, Strong)> {
    let [_, _, class, tracker, .., map, text] = rules.steps;
    let mut found = Vec::new();
    // SAFETY: the engine's own function and its `std::map` by name, in a locked place. What counts a
    // box that is there cannot go meanwhile.
    unsafe {
        let tracker = transmute::<usize, Get>(tracker)(place);
        if tracker == 0 {
            return found;
        }
        let mut nodes = vec![word(word(tracker + map) + 8)];
        while let Some(node) = nodes.pop() {
            if *((node + 0x19) as *const u8) != 0 {
                continue;
            }
            nodes.extend([word(node), word(node + 0x10)]);
            let state = word(node + 0x40);
            let object = word(state + text);
            if object != 0 && word(object) == class {
                found.extend(lock_weak(word(state + text + 8)).map(|held| (object, held)));
            }
        }
    }
    found
}

/// A frame of `data_model` that nobody draws, where Studio's view would prepare it.
///
/// # Safety
/// `data_model` is locked, by this thread or by the job that waits for it.
pub(crate) unsafe fn frame(data_model: usize) {
    let Some(rules) = RULES.get() else {
        return;
    };
    let place = data_model + crate::luau::instance();
    // SAFETY: the locked place, and weak references that are ours until they are let go of here.
    unsafe {
        let mut now = focused(rules, place);
        let there = now.len();
        let mut slid = SLID.lock().unwrap();
        for (text, held) in &now {
            if !slid.iter().any(|s| s[1] == held.0) {
                hold_weak(held.0);
                slid.push([*text, held.0, place]);
            }
        }
        slid.retain(|&[text, count, of]| {
            if !expired(count) {
                if of != place || now[..there].iter().any(|(_, held)| held.0 == count) {
                    return true;
                }
                now.extend(lock_weak(count).map(|held| (text, held)));
            }
            release_weak(count);
            false
        });
        drop(slid);
        if !now.is_empty()
            && let Some(fonts) = fonts(rules, place)
        {
            let work = || now.iter().for_each(|(text, _)| draw(rules, fonts, *text));
            crate::headless::borrowed(data_model, work);
        }
    }
}

/// Studio looks for the letter at a point. A box without the cursor was not in our last frame.
unsafe fn ready(text: usize) {
    let rules = RULES.get().unwrap();
    // SAFETY: a TextBox in its locked place, as the engine's own calls below have it.
    unsafe {
        let layout = text + rules.measure + LAYOUT;
        if *((layout + CURSOR) as *const i32) < 0
            && !crate::headless::drawing()
            && let Some(fonts) = fonts(rules, text)
        {
            draw(rules, fonts, text);
            *((layout + MOVED) as *mut [f32; 2]) = [0.; 2];
        }
    }
}

/// In a text that is set.
unsafe extern "C-unwind" fn find(layout: usize, letter: usize, at: usize) -> usize {
    // SAFETY: the engine's own call, which only a TextBox makes.
    unsafe {
        ready(layout - RULES.get().unwrap().measure - LAYOUT);
        transmute::<usize, Three>(FIND.load(Relaxed))(layout, letter, at)
    }
}

/// In the lines of a text.
unsafe extern "C-unwind" fn seek(text: usize, letter: usize, at: usize) -> usize {
    // SAFETY: the engine's own call for a TextBox.
    unsafe {
        ready(text);
        transmute::<usize, Three>(SEEK.load(Relaxed))(text, letter, at)
    }
}

unsafe fn draw(rules: &Rules, fonts: usize, text: usize) {
    let draw = rules.steps[4];
    type Measure = extern "C-unwind" fn(usize, &mut [f32; 2], &[u32; 3], usize, bool);
    let mut canvas = Canvas {
        methods: METHODS.get().unwrap().as_ptr(),
        none: [0; 63],
        fonts,
    };
    // SAFETY: the engine's own functions for a live TextBox, in the order of its frames.
    unsafe {
        let part = text + rules.measure;
        transmute::<usize, Measure>(method(part, 1))(part, &mut [0.; 2], &[0; 3], 0, false);
        // A text takes from the canvas if it is on a billboard, one byte into the third of these.
        let smooth = *((part + LAYOUT + crate::boards::SMOOTH) as *const u8);
        canvas.none[2] = usize::from(smooth) << 8;
        transmute::<usize, Two>(draw)(text, &raw const canvas as usize);
    }
}

/// What Studio does between laying out the text it is to draw and drawing the letters.
unsafe extern "C-unwind" fn text(
    canvas: &Canvas,
    drawn: *mut [f32; 2],
    _: usize,
    layout: usize,
) -> *mut [f32; 2] {
    let rules = RULES.get().unwrap();
    let [_, _, _, _, _, _, lines, shift, ..] = rules.steps;
    let fonts = canvas.fonts;
    let number = |field: usize| unsafe { *((layout + field) as *const f32) };
    let kind = |field: usize| unsafe { *((layout + field) as *const i32) };
    let is = |field: usize| unsafe { *((layout + field) as *const u8) != 0 };
    let pair = |a: u32, b: u32| u64::from(b) << 32 | u64::from(a);
    // SAFETY: the engine's own functions, objects and fields, which renium-prep compared, in the order
    // in which Studio uses them here.
    unsafe {
        *drawn = [0.; 2];
        let setter = word(fonts + 8);
        transmute::<usize, Two>(method(setter, 5))(setter, layout);
        let scale = transmute::<usize, extern "C-unwind" fn(usize) -> f32>(method(setter, 6));
        let (set, scale) = (word(layout + 8), scale(setter));
        if scale <= 0. {
            return drawn;
        }
        if set == 0 {
            // A switch of Studio's decides if texts are set or drawn by their lines.
            let mut places = vec![[0f32; 2]; kind(0xe0) as u32 as usize];
            let mut state = Lines {
                unit: 1. / scale / if is(0x2f4) { number(0x2f0) } else { 1. },
                high: match is(0x32e) {
                    true => *((word(layout + 0x1f0) + 0x2c) as *const f32),
                    false => number(0x2fc),
                },
                room: [0.; 4],
                at: [0.; 2],
                places: places.as_mut_ptr(),
                count: 0,
                most: places.len() as u32,
                own: [[0.; 2]; 6],
                all: 0,
                letter: [0; 2],
            };
            let by = [0, 0, scale.to_bits() as usize];
            for step in [lines, shift] {
                type Step = extern "C-unwind" fn(&[usize; 3], usize, &mut Lines);
                transmute::<usize, Step>(step)(&by, layout, &mut state);
            }
            return drawn;
        }
        let Some([lock, unlock, whole, fit, size, letters, cursor, slide]) = rules.set else {
            return drawn;
        };
        let [mut x, mut y, width, height] = [0x240, 0x244, 0x248, 0x24c].map(number);
        // How much of the room is before the point.
        let share = |of: [f32; 3], field| of.get(kind(field) as usize).copied().unwrap_or(0.);
        let (along, down) = (share([1., 0., 0.5], 0x274), share([0., 0.5, 1.], 0x278));
        x -= width * along;
        y -= height * down;
        let mut fits = 1.;
        if is(0x326) && is(0x327) && width > 0. && height > 0. {
            let whole = transmute::<usize, extern "C-unwind" fn(f32) -> u32>(whole);
            let room = pair(whole(width * scale), whole(height * scale));
            fits = transmute::<usize, extern "C-unwind" fn(usize, u64) -> f32>(fit)(set, room);
        }
        let mut wide = [0i32; 2];
        transmute::<usize, extern "C-unwind" fn(usize, &mut [i32; 2])>(size)(set, &mut wide);
        let [mut wide, high] = wide.map(|n| n as f32 / 64. * fits / scale);
        let mut some = [0usize; 2];
        transmute::<usize, extern "C-unwind" fn(usize, &mut [usize; 2])>(letters)(set, &mut some);
        if some[1] == 0 {
            wide = 0.;
            x += width * along;
        }
        y += (height - high) * down;
        let mut shown = [0f32; 4];
        let mut at = word(layout + 0x10);
        if is(0x33a) && !is(0x32e) && kind(CURSOR) >= 0 && at != 0 {
            // Studio can receive a new cursor before the selection follows.
            // Correct a local copy just as the renderer does.
            let mut selection = [std::mem::MaybeUninit::<u128>::uninit(); 5];
            if let Some([position, index]) = rules.indices {
                type Convert = extern "C-unwind" fn(usize, u32) -> u32;
                let current = kind(CURSOR) as u32;
                let copy = selection.as_mut_ptr().cast::<u8>();
                std::ptr::copy_nonoverlapping(at as *const u8, copy, 68);
                let range = copy.cast::<[u32; 2]>();
                if transmute::<usize, Convert>(position)(layout, (*range)[1]) != current {
                    *range = [transmute::<usize, Convert>(index)(layout, current); 2];
                    *copy.add(12) = 1;
                }
                at = copy as usize;
            }
            let source = word(fonts);
            if source == 0 {
                return drawn;
            }
            let mut source = transmute::<usize, Get>(method(source, 1))(source);
            let mut open = [0usize; 4];
            type Lock = extern "C-unwind" fn(&mut [usize; 4], &mut usize);
            transmute::<usize, Lock>(lock)(&mut open, &mut source);
            type Cursor =
                extern "C-unwind" fn(&mut [f32; 4], usize, usize, &[usize; 4], &mut f32) -> usize;
            transmute::<usize, Cursor>(cursor)(&mut shown, set, at, &open, &mut wide);
            if open[2] as u8 != 0 {
                transmute::<usize, extern "C-unwind" fn(usize)>(unlock)(open[1]);
            }
            if open[0] != 0 {
                transmute::<usize, extern "C-unwind" fn(usize)>(method(open[0], 2))(open[0]);
            }
            let unit = fits / scale;
            wide *= unit;
            let [left, top, right, bottom] = shown;
            let (right, bottom) = ((right - left) * unit, (bottom - top) * unit);
            let (left, top) = (left * unit + x, top * unit + y);
            let (right, bottom) = (right + left, bottom + top);
            shown = [
                left.min(right),
                top.min(bottom),
                left.max(right),
                top.max(bottom),
            ];
        }
        type Slide = extern "C-unwind" fn(usize, &[f32; 4], u64);
        let room = pair(wide.to_bits(), high.to_bits());
        transmute::<usize, Slide>(slide)(layout, &shown, room);
    }
    drawn
}
