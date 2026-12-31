//! Studio reads the fonts of its own folder into the memory of each process, 4.3 MB in every engine
//! and 5 in a player. In headless they are the files themselves, which all engines share.
use crate::speed::Speed;
use std::ffi::c_void;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::ptr::null;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READONLY,
    UnmapViewOfFile,
};

/// The memory of a smaller file costs less than the pages and addresses of a view.
const LEAST: u64 = 64 << 10;

static READ: [AtomicUsize; 1] = [AtomicUsize::new(0)];
static MAKE: AtomicUsize = AtomicUsize::new(0);
static FOLDER: OnceLock<PathBuf> = OnceLock::new();

pub fn install(base: usize, [slot, make]: [u32; 2]) {
    let folder = std::env::current_exe().ok();
    if let Some(folder) = folder.as_deref().and_then(Path::parent)
        && slot != 0
        && crate::headless::no_shell()
        && Speed::Content.on()
    {
        let _ = FOLDER.set(folder.join("content"));
        MAKE.store(base + make as usize, Relaxed);
        // SAFETY: a virtual function of the mapped host image.
        unsafe {
            crate::frame::replace_slots(base + slot as usize, [read as *const () as usize], &READ);
        }
    }
}

/// `AssetReaderImpl`: a file's bytes for reading only, as a `shared_ptr` that knows what frees them.
unsafe extern "C-unwind" fn read(
    reader: usize,
    out: *mut [usize; 2],
    path: *const [usize; 4],
) -> *mut [usize; 2] {
    type Read =
        unsafe extern "C-unwind" fn(usize, *mut [usize; 2], *const [usize; 4]) -> *mut [usize; 2];
    type Make = unsafe extern "C-unwind" fn(
        *mut [usize; 2],
        *const u8,
        usize,
        unsafe extern "C-unwind" fn(*mut u8, usize),
    ) -> *mut [usize; 2];
    // SAFETY: the engine's own functions; `path` is an MSVC wide string, inline below 8 letters.
    unsafe {
        let text = if (*path)[3] < 8 {
            path as usize
        } else {
            (*path)[0]
        };
        let text = crate::trace::wide(text as *const u16);
        let ours = Path::new(&text).starts_with(FOLDER.get().unwrap());
        if ours && let Some((at, len)) = view(Path::new(&text), LEAST) {
            let make: Make = std::mem::transmute(MAKE.load(Relaxed));
            return make(out, at.cast(), len, close);
        }
        std::mem::transmute::<usize, Read>(READ[0].load(Relaxed))(reader, out, path)
    }
}

unsafe extern "C-unwind" fn close(at: *mut u8, _: usize) {
    // SAFETY: the view that `read` left open, which nobody holds any more.
    unsafe { UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: at.cast() }) };
}

/// The whole of a file for reading, until `UnmapViewOfFile`. `memmap2` keeps a handle of the file
/// besides, which only its own type closes.
pub fn view(path: &Path, least: u64) -> Option<(*mut c_void, usize)> {
    let file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok().filter(|m| m.len() >= least)?.len();
    // SAFETY: a file of the bundle, which stays as it is while an engine runs. The view outlives
    // both handles.
    unsafe {
        let map = CreateFileMappingW(file.as_raw_handle(), null(), PAGE_READONLY, 0, 0, null());
        if map.is_null() {
            return None;
        }
        let view = MapViewOfFile(map, FILE_MAP_READ, 0, 0, 0).Value;
        CloseHandle(map);
        (!view.is_null()).then_some((view, len as usize))
    }
}
