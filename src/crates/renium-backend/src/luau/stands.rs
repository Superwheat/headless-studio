//! A script of a test stands still, at a breakpoint or at an error that the test is to stop at. Without a
//! window nobody sees that, and nobody can press Resume. So the driver tells where it is, and a test's
//! own process does commands meanwhile, as it does for the window. Once a test is to stop, its scripts go
//! on by themselves: the server's last ones save the game.
use super::*;
use crate::signin::string_at;

/// Five original listeners, then Resume, ScriptContext and lua_getinfo.
static OWN: [AtomicUsize; 8] = [const { AtomicUsize::new(0) }; 8];
static PLACES: Mutex<Vec<Place>> = Mutex::new(Vec::new());
/// The Luau thread that the debugger stops.
static STOPS: crate::task::Local<usize> = crate::task::Local::new();

/// How often scripts went on.
static WENT: AtomicU32 = AtomicU32::new(0);

/// An open place, its ScriptContext and its ScriptDebuggerService, where a script of it stands, and
/// whether it is a test that is to stop.
#[derive(Default)]
struct Place {
    model: usize,
    context: usize,
    debugger: usize,
    at: Option<At>,
    ends: bool,
}

/// The error is empty at a breakpoint.
#[derive(Clone, Default)]
struct At {
    script: String,
    line: u32,
    error: String,
}

pub(crate) fn install(base: usize, (sites, helpers): ([[u32; 2]; 5], [u32; 3])) {
    let fixed = crate::fixed::known();
    if !fixed && sites.iter().flatten().chain(&helpers).any(|&v| v == 0) {
        return;
    }
    let address = |old, rva: u32| {
        if fixed {
            crate::fixed::at(old)
        } else {
            base + rva as usize
        }
    };
    OWN[5].store(address(0x4663520, helpers[0]), Relaxed);
    OWN[6].store(address(0x45f1f30, helpers[1]), Relaxed);
    OWN[7].store(address(0x3ad4a90, helpers[2]), Relaxed);
    let hooks = [
        (0x46650d0, 16, stands as *const () as usize),
        (0x4663150, 17, goes_on as *const () as usize),
        (0x46c9310, 16, at_breakpoint as *const () as usize),
        (0x46ca180, 15, at_error as *const () as usize),
        (0x46c8f30, 15, at_caught as *const () as usize),
    ];
    for (((at, n, hook), [rva, size]), own) in hooks.into_iter().zip(sites).zip(&OWN) {
        let n = if fixed { n } else { size as usize };
        // SAFETY: whole instructions at the start of a function that nobody runs yet.
        unsafe { crate::frame::detour(address(at, rva), n, hook, own) }
    }
}

fn own<F: Copy>(index: usize) -> F {
    // SAFETY: the hook that asks names the type of its own function.
    unsafe { std::mem::transmute_copy(&OWN[index].load(Relaxed)) }
}

fn place(places: &mut Vec<Place>, model: usize) -> &mut Place {
    let at = places.iter().position(|p| p.model == model);
    let at = at.unwrap_or_else(|| {
        let new = Place::default();
        places.push(Place { model, ..new });
        places.len() - 1
    });
    &mut places[at]
}

/// The Luau of a place begins, on `t`. A script in the first line stands before that.
pub(super) fn begins(t: L) {
    let s = S(t);
    let [model, context] = [s.global(c"game"), s.service(c"ScriptContext")]
        // SAFETY: an Instance userdata holds its shared_ptr.
        .map(|at| unsafe { *((api().topointer)(t, at) as *const usize) });
    place(&mut PLACES.lock().unwrap(), model - instance()).context = context;
}

/// The test is to stop, or is over. The next one can start while its server still closes.
pub(super) fn ends() {
    for place in PLACES.lock().unwrap().iter_mut() {
        place.ends |= due_threads::of_test(place.context);
    }
    go_on();
}

/// The same for a server in a program of its own.
pub(crate) fn server_ends() {
    for place in PLACES.lock().unwrap().iter_mut() {
        place.ends = true;
    }
    go_on();
}

/// Whether a test stands that is to stop, and where.
fn left() -> Option<(usize, usize)> {
    let places = PLACES.lock().unwrap();
    let mut left = places.iter().filter(|p| p.ends && p.at.is_some());
    left.next().map(|p| (p.model, p.debugger))
}

/// Does what Resume does, once a test that stands is to stop. Studio closes a server that stands as it is,
/// and without the last scripts of its game.
fn go_on() {
    if left().is_none() {
        return;
    }
    let done = crate::qt::on_main(|| {
        let Some((model, debugger)) = left() else {
            return;
        };
        /// All threads go on.
        const CONTINUE: u32 = 3;
        #[repr(C)]
        struct Step(usize, u32, u32);
        // SAFETY: what the debugger does with an answer of `OnStopped`, for a place that stands.
        let done = unsafe {
            locked_still(model, || {
                own::<unsafe extern "C-unwind" fn(*const Step)>(5)(&Step(debugger, CONTINUE, 0))
            })
        };
        line(format_args!("luau: a test that ends goes on: {done:?}"));
    });
    done.unwrap();
}

/// The engine is about to destroy the place.
pub(crate) fn gone(model: usize) {
    if model + instance() == DOCUMENT_GAME.load(Relaxed) {
        STANDS.store(false, Release);
    }
    PLACES.lock().unwrap().retain(|p| p.model != model);
}

/// A script is at a breakpoint. It runs on where Studio's function returns.
unsafe extern "C-unwind" fn at_breakpoint(debugger: usize, l: usize, at: usize) {
    // SAFETY: Studio's own function and arguments.
    unsafe {
        if !runs_on(l) {
            let own = own::<unsafe extern "C-unwind" fn(usize, usize, usize)>(2);
            STOPS.with(l, || own(debugger, l, at));
        }
    }
}

/// A script failed, which the test can be set to stop at.
unsafe extern "C-unwind" fn at_error(debugger: usize, l: usize) {
    // SAFETY: as above.
    unsafe {
        if !runs_on(l) {
            let own = own::<unsafe extern "C-unwind" fn(usize, usize)>(3);
            STOPS.with(l, || own(debugger, l));
        }
    }
}

/// The same for one that `pcall` or a scheduler of the game's catches.
unsafe extern "C-unwind" fn at_caught(l: usize) {
    // SAFETY: as above.
    unsafe {
        if !runs_on(l) {
            let own = own::<unsafe extern "C-unwind" fn(usize)>(4);
            STOPS.with(l, || own(l));
        }
    }
}

/// Whether the script on `l` is of a test that is to stop. A `BindToClose` that begins while another
/// script stands never goes on.
unsafe fn runs_on(l: usize) -> bool {
    // SAFETY: the ScriptContext of a live Luau thread.
    let context = unsafe { own::<unsafe extern "C-unwind" fn(usize) -> usize>(6)(l) };
    let ends = |p: &Place| p.ends && p.context == context;
    PLACES.lock().unwrap().iter().any(ends) || due_threads::ending(context).is_some()
}

/// A place's ScriptDebuggerService hears that a script stopped, and why.
unsafe extern "C-unwind" fn stands(heard: usize, why: *mut u8, error: *mut u8) {
    // SAFETY: Studio's own function and arguments. The first thing the listener keeps is the service.
    unsafe {
        let debugger = *((heard + 0x28) as *const usize);
        let model = crate::spare::place_of(debugger);
        let (mut at, went) = (
            STOPS.get(|&mut l| l).map_or_else(At::default, |l| find(l)),
            WENT.load(Relaxed),
        );
        at.error = string_at(error);
        if at.error.is_empty() && string_at(why) == "exception" {
            at.error = "(not a string)".into();
        }
        place(&mut PLACES.lock().unwrap(), model).debugger = debugger;
        own::<unsafe extern "C-unwind" fn(usize, *mut u8, *mut u8)>(0)(heard, why, error);
        // The game can have let it go on in there.
        if WENT.load(Relaxed) == went {
            tell(model, Some(at));
            go_on();
        }
    }
}

/// It hears that scripts go on.
unsafe extern "C-unwind" fn goes_on(service: *const usize, threads: usize) {
    // SAFETY: as above.
    unsafe {
        WENT.fetch_add(1, Relaxed);
        let model = crate::spare::place_of(*service);
        let told = PLACES
            .lock()
            .unwrap()
            .iter()
            .any(|p| p.model == model && p.at.is_some());
        if told {
            tell(model, None);
        }
        own::<unsafe extern "C-unwind" fn(*const usize, usize)>(1)(service, threads)
    }
}

/// Whether a test's own process has to do commands while a script of it stands. That script can come
/// before the process knows its place.
pub(super) fn serves() {
    let places = PLACES.lock().unwrap();
    let stands = places.iter().any(|p| p.at.is_some());
    STANDS.store(
        stands && DOCUMENT_THREAD.load(Acquire) != 0 && HOLD.get().is_some(),
        Release,
    );
}

fn tell(model: usize, at: Option<At>) {
    let at = {
        let mut places = PLACES.lock().unwrap();
        place(&mut places, model).at = at;
        places.iter().find_map(|p| p.at.clone())
    };
    if at.is_some() {
        on_stands();
    }
    set_debug_stopped(at.is_some());
    serves();
    let (line, stack, exception) = match &at {
        Some(At {
            script,
            line,
            error,
        }) => {
            let frame = renium_ipc::StackFrame {
                script_id: None,
                name: script,
                line: *line,
            };
            (*line, vec![frame], Some(&**error).filter(|e| !e.is_empty()))
        }
        None => (0, Vec::new(), None),
    };
    super::line(format_args!("luau: a test stands at {stack:?}"));
    send(
        0,
        renium_ipc::Message::DebugStateChanged {
            paused: at.is_some(),
            script_id: None,
            line,
            stack: renium_ipc::Batch::Borrowed(&stack),
            exception,
        },
    );
}

/// The line of a script that the Luau thread `l` is at, or the one that called Studio's function there.
/// The debugger's own service answers only once the place has made its first step.
unsafe fn find(l: usize) -> At {
    /// Studio reorders the members of each group of Luau's lua_Debug between builds.
    #[repr(C)]
    struct Info {
        names: [*const c_char; 4],
        numbers: [c_int; 4],
        rest: [u8; 0x110],
    }
    type GetInfo = unsafe extern "C-unwind" fn(usize, c_int, *const c_char, *mut Info) -> c_int;
    // SAFETY: Studio's `lua_getinfo`, for a live thread. It fills all of these, with a text that lies in
    // there or lives as long as the script.
    unsafe {
        let ask = own::<GetInfo>(7);
        let mut info: Info = std::mem::zeroed();
        for level in 0.. {
            // "l" writes just the current line. Only a Lua frame has a positive one.
            if ask(l, level, c"l".as_ptr(), &mut info) == 0 {
                break;
            }
            let Some(line) = info.numbers.into_iter().find(|&n| n > 0) else {
                continue;
            };
            // "s" gives the source, its display name and the kind of function. Luau uses
            // the source past its @ or =, or writes the display name into the record itself.
            ask(l, level, c"s".as_ptr(), &mut info);
            let Some(script) = info.names.into_iter().find(|&name| {
                info.rest.as_ptr_range().contains(&name.cast())
                    || info.names.contains(&name.wrapping_sub(1))
            }) else {
                break;
            };
            return At {
                script: CStr::from_ptr(script).to_string_lossy().into_owned(),
                line: line as u32,
                error: String::new(),
            };
        }
        At::default()
    }
}
