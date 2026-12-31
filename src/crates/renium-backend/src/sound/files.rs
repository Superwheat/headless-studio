//! A picture waits until Studio asks Roblox for nothing any more, and Studio counts sounds in that. It
//! asks for a sound that it doesn't get again and again, several times a second, for as long as the game
//! plays it. With a few of those a picture waited for half a minute, until by chance none was asked
//! for. Now it doesn't wait for sounds. Studio's own count stays as it is.
use std::collections::BTreeMap;
use std::mem::transmute;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// How many sounds each `ContentProvider` asks for.
static ASKED: Mutex<BTreeMap<usize, usize>> = Mutex::new(BTreeMap::new());
static COUNT: AtomicUsize = AtomicUsize::new(0);
static SEND: AtomicUsize = AtomicUsize::new(0);
static ANSWER: AtomicUsize = AtomicUsize::new(0);
static NONE: AtomicUsize = AtomicUsize::new(0);

pub fn install(base: usize) {
    let Some((at, n)) = crate::fixed::start(0x9467b0, 18) else {
        return;
    };
    for (at, hook, own) in [
        (0x9581d1, count as *const () as usize, &COUNT),
        (0x95834d, send as *const () as usize, &SEND),
        (0x536b91a, none as *const () as usize, &NONE),
    ] {
        // SAFETY: a call that nobody runs yet, with the arguments of its hook.
        unsafe { crate::frame::redirect_call(base, crate::fixed::at(at), hook, own) }
    }
    let hook = answer as *const () as usize;
    // SAFETY: whole instructions at the start of a function that nobody runs yet.
    unsafe { crate::frame::detour(at, n, hook, &ANSWER) }
}

/// What a file is, by which Studio tells Roblox apart what it asks for.
unsafe fn is_sound(kind: usize) -> bool {
    // SAFETY: a `std::string`, whose first 15 characters are in it.
    unsafe {
        *((kind + 0x10) as *const [usize; 2]) == [5, 15] && *(kind as *const [u8; 5]) == *b"Audio"
    }
}

fn gone(files: usize) {
    let mut asked = ASKED.lock().unwrap();
    if let Some(n) = asked.get_mut(&files) {
        *n -= 1;
        if *n == 0 {
            asked.remove(&files);
        }
    }
}

/// Studio counts a file that it is about to ask for.
unsafe extern "C-unwind" fn count(
    files: usize,
    to: usize,
    then: usize,
    form: usize,
    id: usize,
    kind: usize,
    more: usize,
) -> usize {
    type Count =
        unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize, usize, usize) -> usize;
    // SAFETY: Studio's own function and arguments, the first a `ContentProvider`.
    unsafe {
        let counted =
            transmute::<usize, Count>(COUNT.load(Relaxed))(files, to, then, form, id, kind, more);
        if is_sound(kind) {
            let mut asked = ASKED.lock().unwrap();
            let n = asked.entry(files).or_default();
            // Some went with an earlier place that was here, and were never answered.
            *n = (*n + 1).min(on_their_way(files));
        }
        counted
    }
}

/// It asks, unless that fails at once. Then it takes the file off its count itself.
#[allow(clippy::too_many_arguments)]
unsafe extern "C-unwind" fn send(
    files: usize,
    failed: *const u32,
    request: *const [usize; 2],
    how: u32,
    a: usize,
    b: usize,
    c: usize,
    d: usize,
    e: usize,
) -> usize {
    type Send = unsafe extern "C-unwind" fn(
        usize,
        *const u32,
        *const [usize; 2],
        u32,
        usize,
        usize,
        usize,
        usize,
        usize,
    ) -> usize;
    // SAFETY: as above. The request says what it is for, and goes with the call.
    unsafe {
        let sound = how != 2 && is_sound((*request)[1] + 0x20);
        let sent = transmute::<usize, Send>(SEND.load(Relaxed))(
            files, failed, request, how, a, b, c, d, e,
        );
        if sound && *failed != 0 {
            gone(files);
        }
        sent
    }
}

unsafe extern "C-unwind" fn answer(asked: *const usize, what: usize) -> usize {
    // SAFETY: as above. What was kept for the answer begins with the `ContentProvider`.
    unsafe {
        if is_sound(asked as usize + 0x58) {
            gone(*asked);
        }
        type Answer = unsafe extern "C-unwind" fn(*const usize, usize) -> usize;
        transmute::<usize, Answer>(ANSWER.load(Relaxed))(asked, what)
    }
}

unsafe fn on_their_way(files: usize) -> usize {
    // SAFETY: the count of a `ContentProvider`, which other threads change.
    unsafe { (*((files + 0x1c8) as *const AtomicUsize)).load(Relaxed) }
}

/// Is there no file on its way that a picture would show?
unsafe extern "C-unwind" fn none(files: usize) -> bool {
    // SAFETY: as above.
    unsafe { on_their_way(files) <= sounds(files) }
}

/// How many of the files on their way are sounds.
pub(crate) fn sounds(files: usize) -> usize {
    ASKED.lock().unwrap().get(&files).copied().unwrap_or(0)
}
