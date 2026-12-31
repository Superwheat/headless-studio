//! Scripts whose source lies on Roblox (`LinkedSource`), as in old gear.
//!
//! Every test asks for these sources anew, and Studio's main thread stands still until each has come or
//! failed. hold.rs keeps files waiting while the line is down, and a silent one fails only after 30 s. A
//! test doesn't wait for that, as in ordinary Studio, and a script that gets none takes what it had last.
//! While the line is known to be down it takes that at once, also one that comes in the midst of a test.
use super::*;
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

/// A test waits so long for an answer about where the sources are.
const PATIENCE: Duration = Duration::from_secs(5);
/// What became of a script's source: it is there.
const CAME: i32 = 1;

/// An MSVC `std::string`.
type Text = [usize; 4];
type May = unsafe extern "C-unwind" fn(usize, usize, usize) -> bool;
type Wait = unsafe extern "C-unwind" fn(usize, usize);
type Put = unsafe extern "C-unwind" fn(*const [usize; 2], *mut i32, *mut [usize; 2]);
type Link = unsafe extern "C-unwind" fn(usize) -> *const u8;

static MAY: AtomicUsize = AtomicUsize::new(0);
static WAIT: AtomicUsize = AtomicUsize::new(0);
static PUT: AtomicUsize = AtomicUsize::new(0);
/// Where a script's vtable has the function that says where its source lies.
static LINK: AtomicUsize = AtomicUsize::new(0);
/// How many tests wait for such sources.
static TESTS: AtomicUsize = AtomicUsize::new(0);
/// The requests of a test that waits, and since when curl has them.
static ASKED: Mutex<BTreeMap<usize, Option<Instant>>> = Mutex::new(BTreeMap::new());

/// # Safety
/// The manifest's places in the mapped host image, which has not started yet.
pub unsafe fn install(base: usize, rules: &Rules) {
    if rules.linked_put == 0 {
        return;
    }
    LINK.store(rules.linked_slot as usize, Release);
    let to = |at: u32, hook, genuine| {
        // SAFETY: caller contract.
        unsafe { crate::frame::redirect_call(base, base + at as usize, hook, genuine) }
    };
    to(rules.linked_may, may as *const () as usize, &MAY);
    to(rules.linked_put, put as *const () as usize, &PUT);
    for &at in &rules.linked_waits {
        to(at, wait as *const () as usize, &WAIT);
    }
}

/// Whether Studio may load a source from there. If not, the script gets none at once.
unsafe extern "C-unwind" fn may(files: usize, link: usize, why: usize) -> bool {
    // SAFETY: Studio's own call, with where the source lies.
    unsafe {
        let text = crate::signin::string_at((link as *const u8).add(8));
        let genuine: May = std::mem::transmute(MAY.load(Acquire));
        !(hold::down() && last(&text).is_some_and(|file| file.exists()))
            && genuine(files, link, why)
    }
}

/// Studio's wait for all sources of a place. The place itself opens only with all of them.
unsafe extern "C-unwind" fn wait(place: usize, from: usize) {
    let test = crate::headless::tested() || crate::luau::edit_data_model() != 0;
    TESTS.fetch_add(test.into(), Relaxed);
    // SAFETY: forwards Studio's own call.
    unsafe { std::mem::transmute::<usize, Wait>(WAIT.load(Acquire))(place, from) };
    TESTS.fetch_sub(test.into(), Relaxed);
}

/// Studio hands over what a request takes to its server, and then how much that is. One such request asks
/// where many files are, with the number and the kind of each.
///
/// # Safety
/// The arguments of `curl_easy_setopt`.
pub unsafe fn asks(handle: usize, option: u32, arg: usize) {
    thread_local!(static BODY: Cell<(usize, usize)> = const { Cell::new((0, 0)) });
    if option == CURLOPT_POSTFIELDS {
        BODY.set((handle, arg));
        ended(handle);
    }
    let (of, body) = BODY.get();
    if option != CURLOPT_POSTFIELDSIZE_LARGE || of != handle || TESTS.load(Relaxed) == 0 {
        return;
    }
    // SAFETY: caller contract.
    let body = unsafe { std::slice::from_raw_parts(body as *const u8, arg) };
    // It is packed, with nothing but the ten bytes that a gzip file begins with at the least.
    let Some(packed) = body.strip_prefix(b"\x1f\x8b\x08\0") else {
        return;
    };
    let packed = packed.get(6..).unwrap_or_default();
    let text = miniz_oxide::inflate::decompress_to_vec_with_limit(packed, 1 << 20);
    if text.is_ok_and(|text| contains_ci(&text, br#""assetType":"Lua""#)) {
        ASKED.lock().unwrap().insert(handle, None);
    }
}

/// curl has it.
pub fn added(handle: usize) {
    if let Some(since) = ASKED.lock().unwrap().get_mut(&handle) {
        since.get_or_insert_with(Instant::now);
    }
}

/// The request is over. Whether a test waited for it.
pub fn ended(handle: usize) -> bool {
    ASKED.lock().unwrap().remove(&handle).is_some()
}

/// When the first one has taken too long, and which it is.
pub fn next() -> Option<(Instant, usize)> {
    let asked = ASKED.lock().unwrap();
    let since = asked.iter().filter_map(|(h, at)| Some(((*at)?, *h)));
    since.min().map(|(at, handle)| (at + PATIENCE, handle))
}

/// The file for what came last from there in this session, which all processes of a test have.
fn last(link: &str) -> Option<PathBuf> {
    let mut hash = DefaultHasher::new();
    link.hash(&mut hash);
    let logs = std::env::var_os("RENIUM_HEADLESS_LOGS")?;
    Some(Path::new(&logs).with_file_name(format!("linked-{:x}", hash.finish())))
}

/// Studio gives a script its source, or says that there is none. It takes over all three.
unsafe extern "C-unwind" fn put(
    script: *const [usize; 2],
    result: *mut i32,
    source: *mut [usize; 2],
) {
    // SAFETY: Studio's own arguments: a `weak_ptr`, a result and the `shared_ptr` of a `std::string`. Mine
    // needs no control block, as it outlives the call.
    unsafe {
        let genuine: Put = std::mem::transmute(PUT.load(Acquire));
        let [at, control] = *script;
        if crate::lock_weak(control) {
            let slot = *(at as *const usize) + LINK.load(Acquire);
            let link: Link = std::mem::transmute(*(slot as *const usize));
            let last = last(&crate::signin::string_at(link(at).add(8)));
            crate::release_shared(control);
            let old = last.as_ref().and_then(|last| std::fs::read(last).ok());
            if *result == CAME {
                let text = (*source)[0] as *const Text;
                let [first, _, len, room] = *text;
                let first = if room > 15 { first } else { text as usize };
                let came = std::slice::from_raw_parts(first as *const u8, len);
                if let Some(last) = last.filter(|_| old.as_deref() != Some(came)) {
                    let _ = std::fs::write(last, came);
                }
            } else if let Some(old) = old {
                let text: Text = [old.as_ptr() as usize, 0, old.len(), old.len().max(16)];
                crate::release_shared((*source)[1]);
                *source = [&raw const text as usize, 0];
                *result = CAME;
                return genuine(script, result, source);
            }
        }
        genuine(script, result, source);
    }
}

#[test]
fn a_waiting_test_asked_for_scripts_among_other_files() {
    let waits = |kind: &str| {
        let text = format!(r#"{{"assets":[{{"assetType":"Image"}},{{"assetType":"{kind}"}}]}}"#);
        let mut body = b"\x1f\x8b\x08\0\0\0\0\0\0\x0b".to_vec();
        body.extend(miniz_oxide::deflate::compress_to_vec(text.as_bytes(), 6));
        body.extend([0; 8]);
        // SAFETY: what Studio does with a handle and its text.
        unsafe {
            asks(7, CURLOPT_POSTFIELDS, body.as_ptr() as usize);
            asks(7, CURLOPT_POSTFIELDSIZE_LARGE, body.len());
        }
        added(7);
        (next().map(|next| next.1), ended(7))
    };
    assert_eq!(waits("Lua"), (None, false));
    TESTS.store(1, Relaxed);
    assert_eq!(waits("Lua"), (Some(7), true));
    assert_eq!(waits("Mesh"), (None, false));
    TESTS.store(0, Relaxed);
}
