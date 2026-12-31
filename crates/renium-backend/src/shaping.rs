//! Reuse a short run of glyphs during one UI update. Studio still chooses
//! the font, scale, language and features for every run, including fallbacks.
use crate::frame::redirect_call;
use std::cell::Cell;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ptr::copy_nonoverlapping as copy;
use std::sync::atomic::{AtomicUsize, Ordering::*};

static UPDATE: AtomicUsize = AtomicUsize::new(0);
static SHAPE: AtomicUsize = AtomicUsize::new(0);
static DROP: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static GENERATION: AtomicUsize = AtomicUsize::new(0);

pub fn install(base: usize, calls: [u32; 4]) {
    let Some([first, second, ui, run]) =
        crate::fixed::sites(base, calls, [0xd380b0, 0xd38136, 0x51259cc, 0xd212bd])
    else {
        return;
    };
    // SAFETY: the preparer checked the buffer, UI update and font owner. Both
    // branches of this font owner's destructor call the same hb_font_destroy.
    for (at, hook, saved) in [
        (first, destroy as *const (), &DROP[0]),
        (second, destroy as *const (), &DROP[1]),
        (ui, update as *const (), &UPDATE),
        (run, shape as *const (), &SHAPE),
    ] {
        unsafe { redirect_call(base, at, hook as usize, saved) };
        if saved.load(Acquire) == 0 {
            break;
        }
    }
}

unsafe extern "C-unwind" fn destroy(font: usize) {
    // An address reused for a different font must miss, even in the same frame.
    GENERATION.fetch_add(1, Release);
    type Destroy = unsafe extern "C-unwind" fn(usize);
    // SAFETY: the original hb_font_destroy.
    unsafe { std::mem::transmute::<usize, Destroy>(DROP[0].load(Acquire))(font) }
}

// Each info and position record is five words. A newly filled buffer
// already has room for that many positions as well (0x3c93a40).
type Glyph = [u32; 5];
const SHORT: usize = 16;

#[derive(Default, Eq, PartialEq)]
struct Key {
    generation: usize,
    font: usize,
    face_and_scale: [u64; 2],
    options: [u64; 3],
    segment: [u64; 2],
    features: [u32; 8],
    text: [u32; SHORT],
    offset: u32,
    len: u32,
    context: [u32; 12],
}

#[derive(Default)]
struct Run {
    key: Key,
    glyphs: [Glyph; SHORT],
    positions: [Glyph; SHORT],
}

#[derive(Default)]
struct Frame {
    count: usize,
    slots: Vec<Run>,
}

thread_local! {
    static FRAME: Cell<Option<Frame>> = const { Cell::new(None) };
}

unsafe extern "C-unwind" fn update(ui: usize, time: usize) {
    let mut outer = FRAME.replace(Some(Frame::default()));
    let _end = crate::luau::Defer(|| FRAME.set(outer.take()));
    type Update = unsafe extern "C-unwind" fn(usize, usize);
    // SAFETY: Studio's UI update in PreRender, with the original arguments.
    unsafe { std::mem::transmute::<usize, Update>(UPDATE.load(Acquire))(ui, time) }
}

// The fields of this build's hb_buffer_t from clear_contents (0x3ccb110),
// add_utf32 (0x3c734a0) and the two getters at 0x3ccb270 and 0x3ccb280.
#[repr(C)]
struct Buffer {
    header: [u64; 2],
    options: [u64; 3],
    limits: [u32; 3],
    content: u32,
    segment: [u64; 2],
    reserved: [u64; 2],
    good: u8,
    output: u8,
    positioned: u8,
    index: u32,
    len: u32,
    out_len: u32,
    capacity: u32,
    info: *mut Glyph,
    out: *mut Glyph,
    pos: *mut Glyph,
    scratch: u32,
    // Up to five code points on either side, then both lengths.
    // clear_contents zeros all twelve words before add_utf32 fills them.
    context: [u32; 12],
}

impl Buffer {
    unsafe fn key(&self, font: usize, features: *const [u32; 8], count: u32) -> Option<Key> {
        // Only left-to-right runs, no variation coordinates.
        if !(1..=SHORT as u32).contains(&self.len)
            || count != 2
            || self.good != 1
            || self.content != 1
            || self.segment[0] as u32 != 4
            || unsafe { *((font + 0x44) as *const u32) } != 0
        {
            return None;
        }
        let mut text = [0; SHORT];
        // SAFETY: one Unicode info per character, two four-word features.
        // This typesetter sets both scales on the resolved font at 0xd38c46.
        unsafe {
            let offset = (*self.info)[2];
            for (i, dst) in text[..self.len as usize].iter_mut().enumerate() {
                let [ch, mask, cluster, ..] = *self.info.add(i);
                if mask != 0 || cluster != offset + i as u32 {
                    return None;
                }
                *dst = ch;
            }
            Some(Key {
                generation: GENERATION.load(Acquire),
                font,
                face_and_scale: *((font + 0x18) as *const [u64; 2]),
                options: self.options,
                segment: self.segment,
                features: features.read_unaligned(),
                text,
                offset,
                len: self.len,
                context: self.context,
            })
        }
    }
}

unsafe extern "C-unwind" fn shape(
    font: usize,
    buffer: *mut Buffer,
    features: *const [u32; 8],
    count: u32,
) {
    type Shape = unsafe extern "C-unwind" fn(usize, *mut Buffer, *const [u32; 8], u32);
    // SAFETY: hb_shape with Studio's font, owned buffer and feature span.
    let original = || unsafe {
        std::mem::transmute::<usize, Shape>(SHAPE.load(Acquire))(font, buffer, features, count)
    };
    let Some(mut frame) = FRAME.take() else {
        return original();
    };
    frame.count += 1;
    // Keep ordinary frames allocation-free.
    if frame.count >= 512
        && let Some(key) = unsafe { (*buffer).key(font, features, count) }
    {
        // Keep the frame's glyph storage below 190 KiB with the wider key.
        const SLOTS: usize = 224;
        if frame.slots.is_empty() {
            frame.slots.resize_with(SLOTS, Run::default);
        }
        let mut hash = DefaultHasher::new();
        // The entire key is compared on every hit.
        key.face_and_scale.hash(&mut hash);
        key.offset.hash(&mut hash);
        key.text[..key.len as usize].hash(&mut hash);
        let run = &mut frame.slots[hash.finish() as usize % SLOTS];
        // SAFETY: only save complete, length-preserving output. Studio reads
        // glyphs and positions immediately, then clears the buffer before reuse.
        unsafe {
            let n = (*buffer).len;
            if run.key == key {
                let b = &mut *buffer;
                copy(run.glyphs.as_ptr(), b.info, n as usize);
                copy(run.positions.as_ptr(), b.pos, n as usize);
                b.content = 2;
                b.positioned = 1;
                b.index = n;
            } else {
                original();
                let b = &*buffer;
                if b.good == 1 && b.content == 2 && b.positioned == 1 && b.len == n && b.index == n
                {
                    run.key = key;
                    copy(b.info, run.glyphs.as_mut_ptr(), n as usize);
                    copy(b.pos, run.positions.as_mut_ptr(), n as usize);
                }
            }
        }
    } else {
        original();
    }
    FRAME.set(Some(frame));
}
