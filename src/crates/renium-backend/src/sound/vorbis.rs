//! Many sounds have identical Vorbis codebooks. After FMOD parses each
//! definition, reuse the read-only tables from a matching live book. Each
//! decoder owns its header and playback state. The last user frees the tables.
use crate::frame::redirect_call;
use std::collections::BTreeMap;
use std::mem::transmute;
use std::sync::Mutex;
use std::sync::atomic::{
    AtomicUsize,
    Ordering::{Acquire, Release},
};

type Shape = [u32; 2]; // dimensions, entries

/// Output of the Vorbis setup packet reader. Map type 0 has no values,
/// type 1 has one list of quantized values for all dimensions.
#[repr(C)]
struct Definition {
    shape: Shape,
    lengths: *const u32,
    map: [u32; 5], // type, minimum, step, precision, sequence
    values: *const u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Book {
    shape: Shape,
    used: u32,
    source: usize,
    tables: [usize; 5],
    bits: [u32; 2],
}

impl Book {
    /// FMOD has already stored the index and length of every used code.
    /// The remaining lengths in the definition must all be zero.
    unsafe fn same_lengths(&self, lengths: &[u32]) -> bool {
        let n = self.used as usize;
        if n < lengths.len() && lengths.iter().filter(|&&len| len != 0).count() != n {
            return false;
        }
        // SAFETY: a completed book with used entries owns both tables, and
        // the caller holds the lock that prevents their final release.
        let indices = unsafe { std::slice::from_raw_parts(self.tables[2] as *const u32, n) };
        let bits = unsafe { std::slice::from_raw_parts(self.tables[3] as *const u8, n) };
        indices
            .iter()
            .zip(bits)
            .all(|(&i, &len)| lengths.get(i as usize) == Some(&u32::from(len)))
    }
}

struct Shared {
    map: [u32; 5],
    values: Box<[u32]>,
    book: Book,
    users: usize,
}

static LIVE: Mutex<BTreeMap<Shape, Vec<Shared>>> = Mutex::new(BTreeMap::new());
static QUANTS: AtomicUsize = AtomicUsize::new(0);
type Quants = unsafe extern "C-unwind" fn(*const Definition) -> u32;
static INIT: AtomicUsize = AtomicUsize::new(0);
static CLEAR: AtomicUsize = AtomicUsize::new(0);
type Init = unsafe extern "C-unwind" fn(usize, *mut Book, *const Definition) -> i32;
type Clear = unsafe extern "C-unwind" fn(usize, *mut Book);

pub fn install(base: usize, calls: [u32; 7]) {
    let Some([end, failed, start, retry, drop_book, decode, quants]) = crate::fixed::sites(
        base,
        calls,
        [
            0x406d2e2, 0x4075c45, 0x4075ba8, 0x4075c98, 0x4070ed0, 0x4070f60, 0x4071a00,
        ],
    ) else {
        return;
    };
    let sites = [
        (end, drop_book, clear as Clear as usize, &CLEAR),
        (failed, drop_book, clear as Clear as usize, &CLEAR),
        (start, decode, init as Init as usize, &INIT),
        (retry, decode, init as Init as usize, &INIT),
    ];
    // SAFETY: worker installs before any sounds. Check every site and cover both
    // ordinary cleanup and failed initialization before sharing any tables.
    if sites
        .iter()
        .any(|&(at, target, _, _)| unsafe { crate::frame::called(at) } != Some(target))
    {
        return;
    }
    QUANTS.store(quants, Release);
    for (at, _, hook, saved) in sites {
        unsafe { redirect_call(base, at, hook, saved) };
        if saved.load(Acquire) == 0 {
            return;
        }
    }
}

unsafe extern "C-unwind" fn init(codec: usize, out: *mut Book, input: *const Definition) -> i32 {
    // SAFETY: the setup reader has filled the length list. Use its own count
    // of quantized values for type 1. Leave explicit value vectors to FMOD.
    let native: Init = unsafe { transmute(INIT.load(Acquire)) };
    let def = unsafe { &*input };
    if def.map[0] > 1 || def.shape.contains(&0) {
        return unsafe { native(codec, out, input) };
    }
    let lengths = unsafe { std::slice::from_raw_parts(def.lengths, def.shape[1] as usize) };
    let values = if def.map[0] == 1 {
        unsafe {
            let count = transmute::<usize, Quants>(QUANTS.load(Acquire))(input);
            std::slice::from_raw_parts(def.values, count as usize)
        }
    } else {
        &[]
    };
    if let Some(group) = LIVE.lock().unwrap().get_mut(&def.shape)
        && let Some(s) = group.iter_mut().find(|s| {
            s.map == def.map && &*s.values == values && unsafe { s.book.same_lengths(lengths) }
        })
    {
        s.users += 1;
        // SAFETY: same complete definition, and no reference to the source
        // in the decoded header. The decoder owns its header until clear.
        unsafe { out.write(s.book) };
        return 0;
    }
    let result = unsafe { native(codec, out, input) };
    if result == 0 {
        let book = unsafe { *out };
        if book.used != 0 && book.source == 0 && book.shape == def.shape {
            let shared = Shared {
                map: def.map,
                values: values.into(),
                book,
                users: 1,
            };
            LIVE.lock()
                .unwrap()
                .entry(def.shape)
                .or_default()
                .push(shared);
        }
    }
    result
}

unsafe extern "C-unwind" fn clear(codec: usize, out: *mut Book) {
    // SAFETY: FMOD has finished using this book, including on setup failure.
    let book = unsafe { &mut *out };
    let key = book.shape;
    let mut live = LIVE.lock().unwrap();
    if let Some(group) = live.get_mut(&key)
        && let Some(i) = group.iter().position(|t| t.book.tables == book.tables)
    {
        group[i].users -= 1;
        if group[i].users == 0 {
            group.swap_remove(i);
            if group.is_empty() {
                live.remove(&key);
            }
        } else {
            book.tables = [0; 5];
        }
    }
    drop(live);
    unsafe { transmute::<usize, Clear>(CLEAR.load(Acquire))(codec, out) }
}
