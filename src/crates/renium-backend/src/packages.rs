//! A package set to a version that Roblox does not give out.
//!
//! `SetPackageVersion` leaves the callback for the end of its request empty. Studio calls that one
//! too when the version does not come, and ends. Here it gets one that does nothing, and whoever
//! asked for the version hears why, as with the method's other errors.
use crate::{frame, qt, trace::line};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering::*};
use windows_sys::Win32::System::LibraryLoader::GetProcAddress;

/// A callback of the engine: its object or where that is, and last the address of its methods, the
/// first of which calls it. A 2 in that says that the object is in place.
type Callback = [usize; 4];
/// An MSVC `std::string`.
type Text = [usize; 4];
/// `(request, answer)`: takes the version as it comes, or the failure.
type Answered = unsafe extern "C-unwind" fn(usize, usize);
type Reason = unsafe extern "C-unwind" fn(usize, *mut Text) -> *const Text;
type Allocate = unsafe extern "C-unwind" fn(usize) -> usize;
type Free = unsafe extern "C-unwind" fn(usize);
type Fail = unsafe extern "C-unwind" fn(usize, *mut Text);

/// Where an answer has its state, 0 for one with the package.
const STATE: usize = 0x10;
/// Where a request has its callbacks for the package and for the end.
const CAME: usize = 0x28;
const END: usize = 0x48;
/// Where `SetPackageVersion`'s own callback has the one of its caller for an error, and the text of
/// that, a `QString`.
const FAILED: usize = 0x20;
const TEXT: usize = 0x40;

static ANSWERED: AtomicUsize = AtomicUsize::new(0);
static ENGINE: OnceLock<Engine> = OnceLock::new();

struct Engine {
    /// Says why an answer has no package.
    reason: Reason,
    /// The methods of `SetPackageVersion`'s own callback.
    methods: usize,
    allocate: Allocate,
    free: Free,
}

pub fn install(base: usize, [refused, prologue, reason, methods]: [u32; 4]) {
    if refused == 0 {
        return;
    }
    // SAFETY: `base` is the module.
    let export = |name: &std::ffi::CStr| unsafe { GetProcAddress(base as _, name.as_ptr().cast()) };
    let (Some(allocate), Some(free)) = (export(c"rbxAllocate"), export(c"rbxDeallocate")) else {
        return line(format_args!("packages: Studio's memory has other names"));
    };
    // SAFETY: functions of the mapped host image and a prologue, per the manifest; a request needs
    // an open place.
    unsafe {
        let _ = ENGINE.set(Engine {
            reason: std::mem::transmute::<usize, Reason>(base + reason as usize),
            methods: base + methods as usize,
            allocate: std::mem::transmute::<usize, Allocate>(allocate as *const () as usize),
            free: std::mem::transmute::<usize, Free>(free as *const () as usize),
        });
        let (at, hook) = (base + refused as usize, answered as Answered as usize);
        frame::detour(at, prologue as usize, hook, &ANSWERED);
    }
}

unsafe extern "C-unwind" fn nothing(_: usize) {}

unsafe extern "C-unwind" fn answered(request: usize, answer: usize) {
    static NOTHING: [unsafe extern "C-unwind" fn(usize); 1] = [nothing];
    // SAFETY: the engine's own request and answer, which this thread has for itself.
    unsafe {
        let end = &mut *((request + END) as *mut Callback);
        if *((answer + STATE) as *const u32) != 0 && end[3] < 8 {
            end[3] = NOTHING.as_ptr() as usize | 2;
            tell((request + CAME) as *const Callback, answer);
        }
        std::mem::transmute::<usize, Answered>(ANSWERED.load(Acquire))(request, answer);
    }
}

/// Hand the reason to whoever called `SetPackageVersion`, if `came` is that method's.
unsafe fn tell(came: *const Callback, answer: usize) {
    let engine = ENGINE.get().unwrap();
    // SAFETY: the method's own callback is too big to be in place, and has what the constants say.
    // The caller's takes a string of the engine's memory and frees it.
    unsafe {
        let [own, .., methods] = *came;
        let failed = (own + FAILED) as *const Callback;
        if methods & !7 != engine.methods || (*failed)[3] < 8 {
            return;
        }
        let mut reason = Text::default();
        (engine.reason)(answer, &mut reason);
        let why = String::from_utf8_lossy(bytes(&reason)).into_owned();
        if reason[3] > 15 {
            (engine.free)(reason[0]);
        }
        let mut why = (qt::borrowed((own + TEXT) as *const _).replace("%1", &why)).into_bytes();
        let len = why.len();
        why.resize(len.max(15) + 1, 0);
        let mut text = [0, 0, len, why.len() - 1];
        let to = if len > 15 {
            text[0] = (engine.allocate)(why.len());
            text[0] as *mut u8
        } else {
            text.as_mut_ptr().cast()
        };
        std::ptr::copy_nonoverlapping(why.as_ptr(), to, why.len());
        let [object, .., methods] = *failed;
        let object = if methods & 2 != 0 {
            failed as usize
        } else {
            object
        };
        (*((methods & !7) as *const Fail))(object, &mut text);
    }
}

unsafe fn bytes(text: &Text) -> &[u8] {
    let [at, _, len, room] = *text;
    let at = if room > 15 {
        at as *const u8
    } else {
        text.as_ptr().cast()
    };
    // SAFETY: a live `std::string`, whose text is in place up to 15 bytes.
    unsafe { std::slice::from_raw_parts(at, len) }
}
