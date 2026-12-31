//! The text of an open script that gets another address.
//!
//! The script editor knows a script by its GUID. An open script that comes back to a place where a copy
//! has that GUID by now gets a new one, or the copy does. The editor then closes the document and makes
//! another with its text, which it hands over where the old document keeps it. That is freed before the
//! text is read, so the editor had an empty document for the script, or Studio ended.
//!
//! A document outlives its place in the same way, as one without a name. One whose place closed before a
//! plugin's wish to open it came up belongs to a place of Studio's own, the last to close. No place was
//! left for the document without a name then, and Studio ended.
use crate::{fixed, frame, spare};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// An MSVC `std::string`.
type Text = [usize; 4];
/// `(editor, address, text)`: closes the editor's document and makes the next one.
type Open = unsafe extern "C-unwind" fn(usize, *const Text, *const Text) -> usize;
/// `(places, address)`: the place of a document, or 0.
type PlaceOf = unsafe extern "C-unwind" fn(usize, *const Text) -> usize;

static OPEN: AtomicUsize = AtomicUsize::new(0);

pub fn install(base: usize, [open, prologue]: [u32; 2]) {
    if open == 0 {
        return;
    }
    let hook = opened as Open as usize;
    // SAFETY: a function of the mapped host image and its prologue, per the manifest.
    unsafe { frame::detour(base + open as usize, prologue as usize, hook, &OPEN) };
}

unsafe extern "C-unwind" fn opened(
    editor: usize,
    address: *const Text,
    text: *const Text,
) -> usize {
    // SAFETY: the engine's own function and arguments. A string has up to 15 bytes in place, and ends
    // with a NUL. Studio only reads this one, for as long as the call lasts. An editor knows all
    // documents, and those the places; Studio looks for the document's place there itself next.
    unsafe {
        if fixed::has(0x8501b30) {
            let documents = *((editor + 8) as *const usize);
            let places = *((documents + 8) as *const usize);
            if spare::studio::<PlaceOf>(0x8501b30)(places, address) == 0 {
                return 0;
            }
        }
        let mut copy = *text;
        let [at, _, len, room] = copy;
        let long =
            (room > 15).then(|| std::slice::from_raw_parts(at as *const u8, len + 1).to_vec());
        if let Some(long) = &long {
            copy[0] = long.as_ptr() as usize;
        }
        std::mem::transmute::<usize, Open>(OPEN.load(Relaxed))(editor, address, &copy)
    }
}
