//! What keys and gamepads have selected in an interface. When its parent hides the selected object,
//! only the next drawn frame finds that out, and Studio then selects another one. So a frame that
//! nobody draws asks the same of Studio, with nothing to draw on.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// See `Headless::selection` in renium-prep; the functions with the image's address.
static RULES: OnceLock<[usize; 9]> = OnceLock::new();
static PICTURE: AtomicUsize = AtomicUsize::new(0);

type Get = extern "C-unwind" fn(usize) -> usize;
type Three = extern "C-unwind" fn(usize, usize, usize);

pub(crate) fn install(base: usize, [picture, rules @ ..]: [u32; 10]) {
    if picture == 0 {
        return;
    }
    let mut n = 0;
    let _ = RULES.set(rules.map(|r| {
        n += 1;
        r as usize + if n <= 5 { base } else { 0 }
    }));
    let hook = draw_picture as *const () as usize;
    // SAFETY: a call of the mapped host image, per the manifest, which has not run.
    unsafe { crate::frame::redirect_call(base, base + picture as usize, hook, &PICTURE) };
}

/// The frame around the selected object.
unsafe extern "C-unwind" fn draw_picture(object: usize, canvas: usize, picture: usize) {
    if canvas != 0 {
        // SAFETY: the engine's own call.
        unsafe {
            std::mem::transmute::<usize, Three>(PICTURE.load(Relaxed))(object, canvas, picture)
        };
    }
}

/// A frame of `data_model` that nobody draws, where Studio's view would prepare it.
///
/// # Safety
/// `data_model` is locked, by this thread or by the job that waits for it.
pub(crate) unsafe fn frame(data_model: usize) {
    let Some(
        &[
            service,
            selected,
            gui,
            class,
            keep,
            enabled,
            kind,
            first,
            count,
        ],
    ) = RULES.get()
    else {
        return;
    };
    let get = |f: usize| unsafe { std::mem::transmute::<usize, Get>(f) };
    // SAFETY: Studio asks the same of the same objects as it draws an enabled interface in a PlayerGui.
    unsafe {
        let service = *(get(service)(data_model + crate::luau::instance()) as *const usize);
        if service == 0 {
            return;
        }
        let object = get(selected)(service);
        if object == 0 {
            return;
        }
        let gui = get(gui)(object);
        if gui == 0 || *((gui + enabled) as *const u8) == 0 {
            return;
        }
        let number = |class: usize, at: usize| u32::from(*((class + at) as *const u16));
        let wanted = std::mem::transmute::<usize, extern "C-unwind" fn() -> usize>(class)();
        let mut above = gui;
        loop {
            above = crate::forget::above(above);
            if above == 0 {
                return;
            }
            let own = number(*((above + kind) as *const usize), first);
            if own.wrapping_sub(number(wanted, first)) <= number(wanted, count) {
                break;
            }
        }
        let work = || std::mem::transmute::<usize, Three>(keep)(service, 0, above);
        crate::headless::borrowed(data_model, work);
    }
}
