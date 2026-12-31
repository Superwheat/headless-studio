//! A test server has already compiled many of the scripts the players will start. Give
//! them one read-only copy at invitation time, until each finishes loading its place.
use super::{How, SCRIPTS, Text, given};
use crate::patch::source;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::sync::Mutex;
use windows_sys::Win32::System::Memory::{FILE_MAP_READ, MapViewOfFile};

/// One sorted entry per script followed by all the bytecode. The first entry's
/// start is also the length of the index. The test processes run the same binary.
#[repr(C)]
struct Entry {
    hash: u64,
    len: usize,
    start: usize,
    end: usize,
}

fn pack() -> Option<(OwnedHandle, usize)> {
    let scripts = SCRIPTS.lock().unwrap();
    if scripts.is_empty() {
        return None;
    }
    let mut at = scripts.len() * size_of::<Entry>();
    let size = at + scripts.values().map(|b| b.len()).sum::<usize>();
    let (base, map) = source::allocate(size)?;
    // SAFETY: this new page-aligned view has room for the index and every script.
    // No player sees it until the server has unmapped the only writable view.
    unsafe {
        let index = base as *mut Entry;
        for (i, (&(hash, len), code)) in scripts.iter().enumerate() {
            let end = at + code.len();
            index.add(i).write(Entry {
                hash,
                len,
                start: at,
                end,
            });
            std::ptr::copy_nonoverlapping(code.as_ptr(), (base + at) as *mut u8, code.len());
            at = end;
        }
    }
    source::unmap(base);
    Some((map, size))
}

pub fn send(last: bool, give: impl FnOnce(usize, &OwnedHandle)) {
    static SERVER: Mutex<Option<(OwnedHandle, usize)>> = Mutex::new(None);
    let mut server = SERVER.lock().unwrap();
    if server.is_none() {
        *server = pack();
    }
    if let Some((map, size)) = &*server {
        give(*size, map);
    }
    if last {
        *server = None;
    }
}

static PLAYER: Mutex<Option<(usize, usize)>> = Mutex::new(None);

pub fn receive(map: OwnedHandle, size: usize) {
    // SAFETY: the server sends one read-only section and its exact length.
    let view = unsafe { MapViewOfFile(map.as_raw_handle(), FILE_MAP_READ, 0, 0, size) };
    if !view.Value.is_null() {
        *PLAYER.lock().unwrap() = Some((view.Value as usize, size));
    }
}

pub(super) fn find(how: &How, text: &[u8]) -> Option<Text> {
    let player = PLAYER.lock().unwrap();
    let &(at, size) = player.as_ref()?;
    // SAFETY: the map starts on a page boundary. Entry consists only of integers.
    // Hold the view until given has copied the bytecode into the engine's string.
    unsafe {
        let bytes = std::slice::from_raw_parts(at as *const u8, size);
        let index = bytes.align_to::<Entry>().1;
        let index = index.get(..index.first()?.start / size_of::<Entry>())?;
        let i = index
            .binary_search_by_key(&how.key(text), |e| (e.hash, e.len))
            .ok()?;
        let e = &index[i];
        Some(given(bytes.get(e.start..e.end)?))
    }
}

pub fn loaded() {
    if let Some((at, _)) = PLAYER.lock().unwrap().take() {
        source::unmap(at);
    }
}
