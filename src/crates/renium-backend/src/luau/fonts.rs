//! The engine loads fonts only in its pictures, so a script that measures text with one that no
//! picture has shown yet would wait for as long as nothing is drawn: at rest, behind a script,
//! without a window, on a test's server. Here they load in each DataModel's own step, and labels that
//! no picture has shown are laid out anew with them too.
use super::*;

/// See `Fonts` in renium-prep. `modules` counts from the DataModel's instance here.
#[derive(Clone, Copy, Deserialize)]
pub struct Rule {
    modules: usize,
    new: usize,
    has: usize,
    get: usize,
    missing: Option<usize>,
    load: usize,
    skip: usize,
    mark: usize,
    answer: (usize, usize),
    layout: usize,
    typesetter: usize,
    measure: usize,
    later: usize,
    flying: (usize, usize),
    file: Option<[usize; 3]>,
}

static RULE: OnceLock<Rule> = OnceLock::new();
static ANSWER: AtomicUsize = AtomicUsize::new(0);

pub(super) fn install(base: usize, rule: Option<Rule>) {
    if let Some(mut rule) = rule.filter(|_| instance() != 0) {
        for f in [
            &mut rule.new,
            &mut rule.has,
            &mut rule.get,
            &mut rule.load,
            &mut rule.typesetter,
            &mut rule.later,
        ] {
            *f += base;
        }
        rule.missing = rule.missing.map(|at| base + at);
        // SAFETY: a jump of six bytes, and a function of eight with two free ones behind it, changed
        // before a place opens. `jrcxz 7`: a layer without a picture has nothing to mark.
        unsafe {
            let mark = base + rule.mark;
            let mut code = [0; 10];
            code[..2].copy_from_slice(&[0xe3, 7]);
            code[2..].copy_from_slice(&*(mark as *const [u8; 8]));
            crate::net::patch_code(mark, &code);
            crate::net::patch_code(base + rule.skip, b"\x66\x0f\x1f\x44\0\0");
        }
        rule.file = rule.file.map(|rvas| rvas.map(|at| base + at));
        let _ = RULE.set(rule);
        if let Some([at, _, _]) = rule.file
            && crate::headless::no_shell()
            && crate::speed::Speed::FontFiles.on()
        {
            // SAFETY: the single read in the fallback loop, before any place opens. Leave
            // the string in rdx and the original return address in the exception table.
            let mut code = [0x90; 22];
            // Preserve Studio's own LEA of the output slot on the stack.
            code[6..10].copy_from_slice(unsafe { &*((at + 13) as *const [u8; 4]) });
            code[10..12].copy_from_slice(b"\x48\xb8");
            code[12..20].copy_from_slice(&(file as *const () as usize).to_le_bytes());
            code[20..].copy_from_slice(b"\xff\xd0");
            unsafe { crate::net::patch_code(at, &code) };
        }
        let (at, prologue) = rule.answer;
        // SAFETY: a function of the mapped host image and its prologue, per the manifest.
        unsafe { crate::frame::detour(base + at, prologue, answer as *const () as usize, &ANSWER) };
    }
}

// Studio keeps fallback files (including a 16 MB CJK font) alive after drawing one
// handle. Let the OS page in the glyphs it uses and share them between processes.
unsafe extern "C-unwind" fn file(out: usize, name: *const usize) -> usize {
    use windows_sys::Win32::System::Memory::{MEMORY_MAPPED_VIEW_ADDRESS, UnmapViewOfFile};

    unsafe extern "C" fn release(data: *mut c_void, _: usize) {
        // SAFETY: called once when the last shared buffer goes away.
        unsafe { UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: data }) };
    }

    let [_, read, buffer] = RULE.get().unwrap().file.unwrap();
    // SAFETY: the path's zero-terminated bytes, inline below capacity 16 as in the original loop.
    let path: *const c_char = unsafe {
        if *name.add(3) < 16 {
            name.cast()
        } else {
            *name as _
        }
    };
    // SAFETY: the same path as above.
    let view = unsafe { CStr::from_ptr(path) }.to_str();
    let view = view
        .ok()
        .and_then(|path| crate::content::view(path.as_ref(), 0));
    // SAFETY: the engine constructs and owns the same shared buffer in either case.
    unsafe {
        if let Some((data, len)) = view {
            type Release = unsafe extern "C" fn(*mut c_void, usize);
            let make: unsafe extern "C-unwind" fn(usize, *mut c_void, usize, Release) =
                std::mem::transmute(buffer);
            make(out, data, len, release);
        } else {
            let read: unsafe extern "C-unwind" fn(usize, *const c_char, usize) =
                std::mem::transmute(read);
            read(out, path, 0);
        }
    }
    out
}

/// Whether they do, or prep left this out for the Studio at hand.
pub(super) fn load_here() -> bool {
    RULE.get().is_some()
}

/// Load what the texts of a DataModel wait for and return its fonts.
///
/// # Safety
/// `game` is a DataModel, under the lock that its pictures and its steps have.
unsafe fn fetch(rule: &Rule, game: usize) -> Option<usize> {
    type Ask = unsafe extern "C" fn(usize) -> bool;
    // SAFETY: functions of the engine, called as its pictures call them.
    unsafe {
        let modules = *((game + rule.modules) as *const usize) & !7;
        let [new, has] = [rule.new, rule.has].map(|f| std::mem::transmute::<usize, Ask>(f));
        let get: unsafe extern "C" fn(usize) -> usize = std::mem::transmute(rule.get);
        let load: unsafe extern "C" fn(usize) = std::mem::transmute(rule.load);
        if !new(0) || !has(modules) {
            return None;
        }
        let fonts = get(modules);
        if rule
            .missing
            .is_none_or(|at| std::mem::transmute::<usize, Ask>(at)(fonts))
        {
            load(fonts);
        }
        Some(fonts)
    }
}

/// In a listener of `Heartbeat`.
pub(super) fn load(l: L) {
    let Some(rule) = RULE.get() else { return };
    let s = S(l);
    let game = s.global(c"game");
    // SAFETY: an Instance userdata holds its shared_ptr; a DataModel's own step runs its listeners.
    unsafe {
        let game = *((api().topointer)(l, game) as *const usize);
        fetch(rule, game - instance());
    }
    s.truncate(game - 1);
}

/// The engine is about to measure a text for a script, whose own font is there. Letters that this
/// font has not, such as Arabic or an emoji, come from others, which the engine asks for only when it
/// measures such a text for the first time. It would answer with the size of the text without them.
unsafe extern "C-unwind" fn answer(request: usize, game: usize, failed: *const [u8; 40]) {
    type Measure = unsafe extern "C" fn(usize, *mut [f32; 2], usize, usize) -> usize;
    type Answer = unsafe extern "C-unwind" fn(usize, usize, *const [u8; 40]);
    let rule = RULE.get().unwrap();
    // SAFETY: the engine's own arguments, used as it does right behind this. `failed` is an
    // `std::optional<std::string>`.
    unsafe {
        if (*failed)[32] == 0
            && let Some(fonts) = fetch(rule, game)
        {
            let typesetter: unsafe extern "C" fn(usize) -> usize =
                std::mem::transmute(rule.typesetter);
            let typesetter = typesetter(fonts);
            let measure = *((*(typesetter as *const usize) + rule.measure) as *const Measure);
            let layout = *((request + rule.layout) as *const usize);
            measure(typesetter, &mut [0.; 2], layout, 0);
            fetch(rule, game);
            let (state, flying) = rule.flying;
            let flying = *((*((fonts + state) as *const usize) + flying) as *const u32);
            // A label, GetTextSize or another request may already have asked
            // for the same fallback. Then this measurement asks for nothing.
            if flying != 0 {
                let later: unsafe extern "C" fn(usize, *const [u8; 40]) =
                    std::mem::transmute(rule.later);
                return later(request, &[0; 40]);
            }
        }
        std::mem::transmute::<usize, Answer>(ANSWER.load(Acquire))(request, game, failed)
    }
}
