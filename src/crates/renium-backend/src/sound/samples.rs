//! Keep FMOD's ordinary sample decode, mixer, and playback. Exchange only the
//! allocation, after the last decoder write and before publication to Roblox.
use crate::patch::source;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering::*};

static SAMPLE: OnceLock<[usize; 3]> = OnceLock::new();
static FINISH: AtomicUsize = AtomicUsize::new(0);
static FREE: AtomicUsize = AtomicUsize::new(0);
type Finish = unsafe extern "C-unwind" fn(usize, u32) -> u32;
type Free = unsafe extern "C-unwind" fn(usize, usize, usize, u32);

pub fn install(base: usize, calls: [u32; 7]) {
    let Some([done, end, position, release, sample @ ..]) = crate::fixed::sites(
        base,
        calls,
        [
            0x3ffbb93, 0x404d2ac, 0x3fcf400, 0x3fad520, 0xa3cfe00, 0xe05f3a0, 0xa3cffa0,
        ],
    ) else {
        return;
    };
    // SAFETY: the two calls of the identified image, before the first sound.
    unsafe {
        if crate::frame::called(done) != Some(position)
            || crate::frame::called(end) != Some(release)
        {
            return;
        }
        crate::frame::redirect_call(base, end, free as Free as usize, &FREE);
        if FREE.load(Acquire) != 0 {
            let _ = SAMPLE.set(sample);
            crate::frame::redirect_call(base, done, finish as Finish as usize, &FINISH);
        }
    }
}

unsafe extern "C-unwind" fn finish(at: usize, position: u32) -> u32 {
    // SAFETY: SystemI has just filled this sample and still owns it exclusively.
    // The sample owns both the original allocation and its aligned data pointer.
    unsafe {
        let &[sample, system, file] = SAMPLE.get().unwrap();
        if *(at as *const usize) == sample {
            let allocation = &mut *((at + 0x168) as *mut usize);
            let data = &mut *((at + 0x160) as *mut usize);
            let len = *((at + 0x48) as *const u32) as usize;
            if *allocation != 0 && len >= source::SAMPLE_MIN {
                // FMOD prepends size and memory type. Preserve the guard samples
                // on both sides, the header and the 16-byte alignment.
                let raw = *allocation - 8;
                let size = *(raw as *const u32) as usize;
                let offset = data.wrapping_sub(raw);
                if raw.is_multiple_of(16)
                    && (16..=144).contains(&offset)
                    && (offset + len..=len + 320).contains(&size)
                    && let Some(view) =
                        source::sample(std::slice::from_raw_parts(raw as *const u8, size))
                {
                    let old = std::mem::replace(allocation, view + 8);
                    *data = view + offset;
                    // Return the decode buffer with SampleSoftware's own pool and tag.
                    let system = *(system as *const usize);
                    let pool = *((system + 0x1a0) as *const usize);
                    std::mem::transmute::<usize, Free>(FREE.load(Acquire))(pool, old, file, 0x48);
                }
            }
        }
        std::mem::transmute::<usize, Finish>(FINISH.load(Acquire))(at, position)
    }
}

unsafe extern "C-unwind" fn free(pool: usize, buf: usize, path: usize, line: u32) {
    // SampleSoftware has waited for the mixer and disconnected the sample.
    if !source::release_sample(buf - 8) {
        // SAFETY: an ordinary buffer with the original free call's arguments.
        unsafe { std::mem::transmute::<usize, Free>(FREE.load(Acquire))(pool, buf, path, line) }
    }
}
