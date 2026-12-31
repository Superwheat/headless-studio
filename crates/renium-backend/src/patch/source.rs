//! Share interned sources with the test server, and hulls and samples
//! with both server and players. Only read handles cross processes. Each sample
//! gets a private copy of any page FMOD writes, e.g. around a new loop point.
use crate::luau::bytecode::players;
use std::collections::{BTreeMap, HashMap};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null;
use std::sync::atomic::{
    AtomicU32, AtomicUsize,
    Ordering::{Acquire, Release},
};
use std::sync::{LazyLock, Mutex};
use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, FALSE, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::System::Memory::*;

mod hulls;

pub const MIN: usize = 1024;
pub const SAMPLE_MIN: usize = 64 * 1024;
type Export = (u64, OwnedHandle);
static LIVE: Mutex<BTreeMap<usize, Option<Export>>> = Mutex::new(BTreeMap::new());
#[derive(Default)]
struct Samples {
    maps: BTreeMap<u64, OwnedHandle>,
    // The server and players can finish decoding the same sounds after the
    // invitation. Only those in one test look for each other's new samples.
    group: Option<u128>,
}
static SAMPLES: LazyLock<Mutex<Samples>> = LazyLock::new(Default::default);
// The key only selects a candidate. Always compare every byte.
const AUDIO: u64 = 1 << 63;
const HULL: u64 = 1 << 62;
const CODE: u64 = AUDIO | HULL;

// A section per hull costs hundreds of round trips to the Wine server.
// Edit appends aligned records. Each child sees only the prefix
// that was complete at launch. Only the flag in a hull's length can change.
const BATCH: usize = 1024 * 1024;
struct Block {
    base: usize,
    used: usize,
    refs: usize,
    map: OwnedHandle,
}

impl Drop for Block {
    fn drop(&mut self) {
        unmap(self.base);
    }
}

#[derive(Default)]
struct Packs {
    blocks: Vec<Block>,
    incoming: HashMap<u64, (usize, usize)>,
}

static SOURCES: LazyLock<Mutex<Packs>> = LazyLock::new(Mutex::default);
static HULLS: LazyLock<Mutex<Packs>> = LazyLock::new(Mutex::default);

impl Packs {
    fn receive(&mut self, map: OwnedHandle, used: usize) {
        // SAFETY: the published data is immutable. Edit may still mark a
        // successfully built shape in the aligned, atomic length field.
        unsafe {
            let at = MapViewOfFile(map.as_raw_handle(), FILE_MAP_READ, 0, 0, used).Value;
            if at.is_null() {
                return;
            }
            self.blocks.push(Block {
                base: at as usize,
                used,
                refs: 0,
                map,
            });
            let base = at as usize;
            let mut offset = 0;
            while offset + 16 <= used {
                let len =
                    (*((base + offset) as *const AtomicUsize)).load(Acquire) & !hulls::ACCEPTED;
                let key = *((base + offset + 8) as *const u64);
                offset += 16;
                if len > used - offset {
                    break;
                }
                self.incoming.insert(key, (base + offset, len));
                offset += len.next_multiple_of(16);
            }
        }
    }

    fn containing(&self, at: usize) -> Option<usize> {
        self.blocks
            .iter()
            .position(|b| at.wrapping_sub(b.base) < b.used)
    }

    fn store(&mut self, bytes: &[u8], child: bool) -> Option<usize> {
        if (child && self.incoming.is_empty()) || self.containing(bytes.as_ptr() as usize).is_some()
        {
            return None;
        }
        let key = super::text::add(bytes.len() as u64, bytes);
        if child {
            let &(at, len) = self.incoming.get(&key)?;
            // SAFETY: the incoming index keeps every received block mapped.
            if unsafe { std::slice::from_raw_parts(at as *const u8, len) } != bytes {
                return None;
            }
            let i = self.containing(at)?;
            self.blocks[i].refs += 1;
            return Some(at);
        }
        let size = 16 + bytes.len().next_multiple_of(16);
        if self.blocks.last().is_none_or(|b| b.used + size > BATCH) {
            let (base, map) = allocate(size.max(BATCH))?;
            self.blocks.push(Block {
                base,
                used: 0,
                refs: 0,
                map,
            });
        }
        let b = self.blocks.last_mut()?;
        let at = b.base + b.used;
        // SAFETY: this unpublished tail is disjoint from all existing data.
        unsafe {
            (at as *mut [u64; 2]).write([bytes.len() as u64, key]);
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), (at + 16) as *mut u8, bytes.len());
        }
        b.used += size;
        b.refs += 1;
        Some(at + 16)
    }

    fn settled(&mut self) {
        self.incoming = HashMap::new();
        self.blocks.retain(|b| b.refs != 0);
    }

    fn release(&mut self, at: usize) -> bool {
        let Some(i) = self.containing(at) else {
            return false;
        };
        self.blocks[i].refs -= 1;
        if self.blocks[i].refs == 0 && self.incoming.is_empty() {
            self.blocks.swap_remove(i);
        }
        true
    }
}

static POINTS: AtomicUsize = AtomicUsize::new(0);
static FREE_POINTS: AtomicUsize = AtomicUsize::new(0);
type Points = unsafe extern "C-unwind" fn(*mut usize, usize) -> *mut usize;
type Free = unsafe extern "C-unwind" fn(usize);

pub fn install(base: usize, sites: [u32; 4]) {
    let [make, end, build, release] = if !sites.contains(&0) {
        sites.map(|at| base + at as usize)
    } else if crate::fixed::known() {
        // Earlier manifests on the two known images.
        [0x45b9a7c, 0x45b8a32, 0x4581b49, 0x45b89a0].map(crate::fixed::at)
    } else {
        return;
    };
    hulls::install(base, build, release);
    // SAFETY: calls inside btConvexHullShape's constructor and destructor, before use.
    unsafe {
        if crate::fixed::known()
            && (*(make as *const [u8; 5]) != [0xe8, 0xff, 0xfc, 0xff, 0xff]
                || *(end as *const [u8; 5]) != [0xe8, 0x89, 0x1c, 0xd0, 0xff])
        {
            return;
        }
        crate::frame::redirect_call(base, end, free_points as Free as usize, &FREE_POINTS);
        if FREE_POINTS.load(Acquire) != 0 {
            crate::frame::redirect_call(base, make, points as Points as usize, &POINTS);
        }
    }
}

unsafe extern "C-unwind" fn points(out: *mut usize, input: usize) -> *mut usize {
    // SAFETY: Studio has filled the array of three SIMD vectors per group of four
    // points. The shape only reads it. Moves transfer the pointer, copies own a new one.
    unsafe {
        let make: Points = std::mem::transmute(POINTS.load(Acquire));
        let result = make(out, input);
        let data = *out.add(1);
        let size = *out.add(2) * 48;
        if size != 0 {
            let bytes = std::slice::from_raw_parts(data as *const u8, size);
            let shared = HULLS
                .lock()
                .unwrap()
                .store(bytes, crate::qt::test_process());
            if let Some(at) = shared {
                *out.add(1) = at;
                let free: Free = std::mem::transmute(FREE_POINTS.load(Acquire));
                free(data);
            }
        }
        result
    }
}

unsafe extern "C-unwind" fn free_points(at: usize) {
    if !HULLS.lock().unwrap().release(at) {
        // SAFETY: Studio still owns this array.
        let free: Free = unsafe { std::mem::transmute(FREE_POINTS.load(Acquire)) };
        unsafe { free(at) };
    }
}

/// Edit sends to the server. The server forwards hulls and sounds to each
/// player along with the scripts it has compiled by the first invitation.
pub fn send(child: HANDLE, command: &mut String, last_player: Option<bool>) {
    use std::fmt::Write;
    let mut send = |key: u64, map: &OwnedHandle| {
        if let Ok(handle) =
            crate::launch::duplicate(map.as_raw_handle(), child, FILE_MAP_READ, FALSE)
        {
            let _ = write!(command, "\0{key},{}", handle as usize);
        }
    };
    for (key, map) in LIVE.lock().unwrap().values().flatten() {
        send(*key, map);
    }
    if last_player.is_none() {
        for b in &SOURCES.lock().unwrap().blocks {
            send(b.used as u64, &b.map);
        }
    }
    for b in &HULLS.lock().unwrap().blocks {
        send(HULL | b.used as u64, &b.map);
    }
    for (key, map) in &SAMPLES.lock().unwrap().maps {
        send(*key, map);
    }
    if let Some(last) = last_player
        && super::test_sources()
        && crate::speed::Speed::PlayerBytecode.on()
    {
        players::send(last, |size, map| send(CODE | size as u64, map));
    }
    if last_player.is_some() && crate::headless::no_shell() && crate::speed::Speed::LateSamples.on()
    {
        let mut samples = SAMPLES.lock().unwrap();
        if samples.group.is_none() {
            let mut id = 0u128;
            // SAFETY: the identifier takes 16 bytes, aligned for a GUID.
            if unsafe { windows_sys::Win32::System::Com::CoCreateGuid((&raw mut id).cast()) } == 0 {
                samples.group = Some(id);
            }
        }
        if let Some(id) = samples.group {
            let _ = write!(command, "\0audio{id}");
        }
    }
}

pub fn receive(command: &mut String) -> impl FnOnce() + use<> {
    if let Some((line, list)) = command.split_once('\0') {
        let mut samples = SAMPLES.lock().unwrap();
        for pair in list.split('\0') {
            if let Some(id) = pair.strip_prefix("audio") {
                samples.group = id.parse().ok();
            } else if let Some((key, handle)) = pair.split_once(',')
                && let (Ok(key), Ok(handle)) = (key.parse::<u64>(), handle.parse::<usize>())
            {
                // SAFETY: the parent duplicated these handles into this process, once.
                let map = unsafe { OwnedHandle::from_raw_handle(handle as _) };
                if key & CODE == CODE {
                    players::receive(map, (key & !CODE) as usize);
                } else if key & HULL != 0 {
                    HULLS.lock().unwrap().receive(map, (key & !HULL) as usize);
                } else if key & AUDIO != 0 {
                    samples.maps.insert(key, map);
                } else {
                    SOURCES.lock().unwrap().receive(map, key as usize);
                }
            }
        }
        command.truncate(line.len());
    }
    hulls::prepare()
}

pub fn loaded() {
    hulls::loaded();
    // Release batches missing from the test, e.g. prior edits.
    SOURCES.lock().unwrap().settled();
    players::loaded();
}

pub fn settled() {
    // Sound loads asynchronously and the server passes its handles on at join.
    // Once startup settles the views stand on their own.
    *SAMPLES.lock().unwrap() = Samples::default();
    HULLS.lock().unwrap().settled();
}

pub fn release(at: usize) -> bool {
    SOURCES.lock().unwrap().release(at) || HULLS.lock().unwrap().release(at)
}

pub fn release_sample(at: usize) -> bool {
    if LIVE.lock().unwrap().remove(&at).is_none() {
        return false;
    }
    unmap(at);
    true
}

pub(crate) fn unmap(at: usize) {
    // SAFETY: the last owner has finished with the view.
    unsafe {
        UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: at as _ });
    }
}

fn view(map: &OwnedHandle, bytes: &[u8]) -> Option<usize> {
    // SAFETY: the mapped span covers the complete allocation or the call fails.
    unsafe {
        let view = MapViewOfFile(map.as_raw_handle(), FILE_MAP_COPY, 0, 0, bytes.len());
        let at = view.Value.cast::<u8>();
        if at.is_null() {
            return None;
        }
        // A named section can be visible before the first decoder finishes
        // copying. Use FMOD's nonzero allocation size as the ready bit.
        if (*at.cast::<AtomicU32>()).load(Acquire) == 0
            || std::slice::from_raw_parts(at, bytes.len()) != bytes
        {
            UnmapViewOfFile(view);
            return None;
        }
        Some(at as usize)
    }
}

fn section(size: usize, name: Option<&str>) -> Option<(OwnedHandle, bool)> {
    let name = name.map(crate::c16);
    // SAFETY: a page-file section, unnamed or with a NUL-terminated name.
    unsafe {
        let file = CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            null(),
            PAGE_READWRITE,
            0,
            size.try_into().ok()?,
            name.as_ref().map_or(null(), |n| n.as_ptr()),
        );
        if file.is_null() {
            return None;
        }
        let existing = name.is_some() && GetLastError() == ERROR_ALREADY_EXISTS;
        Some((OwnedHandle::from_raw_handle(file), existing))
    }
}

fn writable(map: &OwnedHandle, size: usize) -> Option<usize> {
    // SAFETY: only the creator maps a writable view.
    let at = unsafe { MapViewOfFile(map.as_raw_handle(), FILE_MAP_WRITE, 0, 0, size) }.Value;
    (!at.is_null()).then_some(at as usize)
}

pub(crate) fn allocate(size: usize) -> Option<(usize, OwnedHandle)> {
    let (map, _) = section(size, None)?;
    Some((writable(&map, size)?, map))
}

fn create(bytes: &[u8], name: Option<&str>) -> Option<(usize, OwnedHandle)> {
    let (map, existing) = section(bytes.len(), name)?;
    if !existing {
        let (size, body) = bytes.split_first_chunk::<4>()?;
        let ptr = writable(&map, bytes.len())?;
        // SAFETY: the fresh section holds the whole allocation. The base is
        // page aligned and remains zero until the payload is complete.
        unsafe {
            std::ptr::copy_nonoverlapping(body.as_ptr(), (ptr + 4) as *mut u8, body.len());
            (*(ptr as *const AtomicU32)).store(u32::from_ne_bytes(*size), Release);
        }
        unmap(ptr);
    }
    Some((view(&map, bytes)?, map))
}

pub fn store(bytes: &[u8]) -> Option<usize> {
    if bytes.len() <= MIN || !crate::headless::no_shell() {
        return None;
    }
    // Only final v8 hulls go on to the players. Script sources stay
    // between Edit and the server, in separate sections.
    let child = crate::qt::test_process();
    if !bytes.starts_with(b"CSGPHS\x08\0\0\0") {
        return SOURCES.lock().unwrap().store(bytes, child);
    }
    let at = HULLS.lock().unwrap().store(bytes, child)?;
    if child {
        hulls::queue(at, bytes.len());
    }
    Some(at)
}

pub fn sample(bytes: &[u8]) -> Option<usize> {
    let from = bytes.as_ptr() as usize;
    if LIVE.lock().unwrap().contains_key(&from) {
        return None;
    }
    let hash = super::text::add(bytes.len() as u64, bytes) & !HULL;
    let key = hash | AUDIO;
    let mut export = None;
    let at = if crate::qt::test_process() {
        let mut samples = SAMPLES.lock().unwrap();
        if let Some(map) = samples.maps.get(&key) {
            view(map, bytes)?
        } else {
            let group = samples.group?;
            let name = format!("Local\\ReniumAudio{group:x}_{key:x}");
            let (at, map) = create(bytes, Some(&name))?;
            samples.maps.insert(key, map);
            at
        }
    } else {
        // Solo and Edit may decode the same sound in this process.
        let same = (|| {
            let live = LIVE.lock().unwrap();
            let (_, map) = live.values().flatten().find(|(k, _)| *k == key)?;
            let map = map.try_clone().ok()?;
            Some((view(&map, bytes)?, map))
        })();
        let (at, map) = same.or_else(|| create(bytes, None))?;
        export = Some((key, map));
        at
    };
    LIVE.lock().unwrap().insert(at, export);
    Some(at)
}

#[test]
fn shared_hulls_outlive_the_sender_and_the_index() {
    let (mut edit, mut child) = (Packs::default(), Packs::default());
    let (a, b) = (b"first\0", b"second\0");
    let at = edit.store(a, false).unwrap();
    // A confirmed first shape must leave the following record reachable.
    hulls::confirm(&edit, at, a.len() - 1);
    edit.store(b, false).unwrap();
    let block = &edit.blocks[0];
    child.receive(block.map.try_clone().unwrap(), block.used);
    drop(edit);
    let first = child.store(a, true).unwrap();
    let second = child.store(b, true).unwrap();
    assert_eq!(second % 16, 0);
    child.settled();
    assert!(child.release(first));
    assert_eq!(child.blocks.len(), 1);
    // SAFETY: the second string still owns its reference to the shared block.
    assert_eq!(
        unsafe { std::slice::from_raw_parts(second as *const u8, b.len()) },
        b
    );
    assert!(child.release(second));
    assert!(child.blocks.is_empty());
}

#[test]
fn loop_edits_stay_in_their_own_sample() {
    let pcm = [7; 4096];
    let name = format!("Local\\ReniumAudioTest{}", std::process::id());
    let (a, map) = create(&pcm, Some(&name)).unwrap();
    assert!(create(&[8; 4096], Some(&name)).is_none());
    let (b, _other) = create(&pcm, Some(&name)).unwrap();
    // SAFETY: both private views span the whole sample until unmapped below.
    unsafe {
        *(a as *mut u8) = 1;
        assert_eq!(*(b as *const u8), 7);
        *(b as *mut u8) = 2;
        let fresh = view(&map, &pcm).unwrap();
        for at in [a, b, fresh] {
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: at as _ });
        }
    }
}
