//! Studio interns identical script text within a process. Back its immutable strings with
//! the same pages in every process. Only the string arm of SharedString's variant is involved.
//!
//! In the patch the text of all scripts is one chunk, 18 MB that unpack to 91. `renium-prep` has
//! unpacked it into the bundle, and beside it lies the same chunk with a short mark for each text.
//! The engine reads that one, and a mark becomes its text where the engine takes it into its pool.
use super::source;
use crate::task::stack;
use memmap2::Mmap;
use std::os::windows::fs::OpenOptionsExt;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

static MOVE: [AtomicUsize; 1] = [AtomicUsize::new(0)];
static DROP: [AtomicUsize; 1] = [AtomicUsize::new(0)];
// Studio loads its Edit tools on several threads, even after the document is ready.
// Their scripts live with the editor. Separate servers and players have no Edit tools.
static PLUGINS: OnceLock<Mmap> = OnceLock::new();

pub fn install(base: usize, [take, free]: [u32; 2]) {
    if crate::headless::no_shell()
        && !crate::qt::test_process()
        && let Some(bytes) = open("plugin-text.pack")
    {
        let _ = PLUGINS.set(bytes);
    }
    // SAFETY: the two tables in the host, verified by prep before the first patch is read.
    unsafe {
        crate::frame::replace_slots(base + free as usize, [destroy as *const () as usize], &DROP);
        crate::frame::replace_slots(
            base + take as usize,
            [move_text as *const () as usize],
            &MOVE,
        );
    }
}

struct View {
    bytes: Mmap,
    /// One for each patch reader and each live string that points into the file.
    refs: usize,
    /// Their stacks. A reader may wait inside the engine, whose task then goes on on another thread.
    readers: Vec<usize>,
}

static VIEW: Mutex<Option<View>> = Mutex::new(None);
/// How many readers there are.
static READERS: AtomicUsize = AtomicUsize::new(0);

pub struct Reader;

/// Before the number of a text, eight hexadecimal digits, in the chunk that stands in for the patch's.
const MARK: &[u8] = b"renium\0";

pub(crate) fn open(name: &str) -> Option<Mmap> {
    let path = std::env::current_exe().ok()?.with_file_name(name);
    let file = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(path)
        .ok()?;
    // SAFETY: the read-only mapping keeps the bundle file open without write sharing.
    unsafe { Mmap::map(&file) }.ok()
}

/// Whether this is inside of what a `Reader` is for.
pub fn is_reader() -> bool {
    READERS.load(Relaxed) != 0
        && (VIEW.lock().unwrap().as_ref()).is_some_and(|v| v.readers.contains(&stack()))
}

pub fn reading() -> Option<Reader> {
    if MOVE[0].load(Relaxed) == 0 || is_reader() {
        return None;
    }
    let mut view = VIEW.lock().unwrap();
    if view.is_none() {
        let bytes = open("patch-text.pack")?;
        *view = Some(View {
            bytes,
            refs: 0,
            readers: Vec::new(),
        });
    }
    let v = view.as_mut()?;
    v.refs += 1;
    v.readers.push(stack());
    READERS.fetch_add(1, Relaxed);
    Some(Reader)
}

fn release(view: &mut Option<View>) {
    let v = view.as_mut().unwrap();
    v.refs -= 1;
    if v.refs == 0 {
        *view = None;
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        let mut view = VIEW.lock().unwrap();
        view.as_mut().unwrap().readers.retain(|&r| r != stack());
        READERS.fetch_sub(1, Relaxed);
        release(&mut view);
    }
}

fn offset(bytes: &[u8], i: usize) -> Option<usize> {
    Some(u32::from_le_bytes(bytes.get(4 * i..4 * i + 4)?.try_into().ok()?) as usize)
}

/// Check every byte including the terminator. A missing or different script takes the
/// ordinary path, e.g. when Studio updates its plugins.
fn find<'a>(bytes: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    let (mut lo, mut hi) = (0, (offset(bytes, 0)? / 4).checked_sub(1)?);
    while lo < hi {
        let mid = (lo + hi) / 2;
        let text = bytes.get(offset(bytes, mid)?..offset(bytes, mid + 1)?)?;
        match text.cmp(key) {
            std::cmp::Ordering::Equal => return Some(text),
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
        }
    }
    None
}

/// The text of a mark, with its terminator.
fn marked<'a>(bytes: &'a [u8], mark: &[u8]) -> Option<&'a [u8]> {
    let digits = std::str::from_utf8(mark.strip_prefix(MARK)?).ok()?;
    let i = usize::from_str_radix(digits, 16).ok()?;
    bytes.get(offset(bytes, i)?..offset(bytes, i + 1)?)
}

/// The chunk with the marks, for one that reads a patch whose largest chunk has these sizes
/// and, as `read` gives them, the bytes that `renium-prep` unpacked. It is there while `Reader` is.
pub fn stand_in(sizes: [u32; 2], mut read: impl FnMut(&mut [u8])) -> Option<*const [u8]> {
    if !is_reader() {
        return None;
    }
    let view = VIEW.lock().unwrap();
    let bytes = &view.as_ref()?.bytes[..];
    let (rest, sum) = bytes.split_last_chunk()?;
    let (rest, there) = rest.split_last_chunk::<8>()?;
    if *there != u64::to_le_bytes(u64::from(sizes[0]) | u64::from(sizes[1]) << 32) {
        return None;
    }
    let chunk: *const [u8] = rest.get(offset(rest, offset(rest, 0)? / 4 - 1)?..)?;
    let sum = u64::from_le_bytes(*sum);
    drop(view);
    let (mut left, mut found) = (sizes[0] as usize, 0);
    let mut piece = vec![0; 1 << 16];
    while left > 0 {
        let n = left.min(piece.len());
        read(&mut piece[..n]);
        found = add(found, &piece[..n]);
        left -= n;
    }
    (found == sum).then_some(chunk)
}

/// The last bytes of the file while there is a `Reader`: what tells its patch from another version's.
pub fn stamp() -> Option<[u8; 16]> {
    VIEW.lock().unwrap().as_ref()?.bytes.last_chunk().copied()
}

/// `renium-prep` has the same. The engine checks the signature of the file: this only tells one
/// version of it from another.
pub(super) fn add(sum: u64, bytes: &[u8]) -> u64 {
    let mix = |sum: u64, word| {
        (sum ^ u64::from_le_bytes(word))
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .rotate_left(29)
    };
    let (words, tail) = bytes.as_chunks::<8>();
    let sum = words.iter().copied().fold(sum, mix);
    if tail.is_empty() {
        return sum;
    }
    let mut word = [0; 8];
    word[..tail.len()].copy_from_slice(tail);
    mix(sum, word)
}

fn shared(bytes: &[u8]) -> Option<usize> {
    if let Some(pack) = PLUGINS.get() {
        if pack.as_ptr_range().contains(&bytes.as_ptr()) {
            return None;
        }
        if let Some(same) = find(pack, bytes) {
            return Some(same.as_ptr() as usize);
        }
    }
    source::store(bytes)
}

type Move = unsafe extern "C" fn(*mut usize, *mut usize);
type Destroy = unsafe extern "C" fn(*mut usize);

unsafe extern "C" fn move_text(to: *mut usize, from: *mut usize) {
    // SAFETY: MSVC std::string. Only strings too large for inline storage have a pointer.
    unsafe {
        let len = *from.add(2);
        if is_reader() {
            // Both copies of a test ask for the same mark, so the pool keeps one text for them.
            if len == MARK.len() + 8
                && let mark = std::slice::from_raw_parts(from.cast::<u8>(), len)
                && let Some(view) = &mut *VIEW.lock().unwrap()
                && let Some(text) = marked(&view.bytes, mark)
            {
                let len = text.len() - 1;
                to.cast::<[usize; 4]>()
                    .write([text.as_ptr() as usize, 0, len, len]);
                view.refs += 1;
                return;
            }
        } else if len >= 128 {
            let data = *from as *const u8;
            let bytes = std::slice::from_raw_parts(data, len + 1);
            // Subsequent moves transfer the original pointer. Never copy a
            // plugin's mapped text into a section for the test server.
            if let Some(at) = shared(bytes) {
                to.cast::<[usize; 4]>().write([at, 0, len, len]);
                return;
            }
        }
        std::mem::transmute::<usize, Move>(MOVE[0].load(Relaxed))(to, from);
    }
}

unsafe extern "C" fn destroy(text: *mut usize) {
    // SAFETY: the variant destroys each moved-in string once. A mapped pointer holds a
    // reference, so the file cannot go away before we recognize and release it here.
    unsafe {
        if *text.add(3) >= 128 {
            let data = *text as *const u8;
            if *text.add(3) >= source::MIN && source::release(data as usize) {
                return;
            }
            if PLUGINS
                .get()
                .is_some_and(|v| v.as_ptr_range().contains(&data))
            {
                return;
            }
            let mut view = VIEW.lock().unwrap();
            if view
                .as_ref()
                .is_some_and(|v| v.bytes.as_ptr_range().contains(&data))
            {
                release(&mut view);
                return;
            }
        }
        std::mem::transmute::<usize, Destroy>(DROP[0].load(Relaxed))(text);
    }
}

#[test]
fn only_whole_matching_scripts_can_borrow_storage() {
    let bytes = b"\x0c\0\0\0\x0e\0\0\0\x12\0\0\0a\0a\0b\0";
    assert_eq!(find(bytes, b"a\0"), Some(&bytes[12..14]));
    assert_eq!(find(bytes, b"a\0b\0"), Some(&bytes[14..]));
    assert_eq!(find(bytes, b"a\0c\0"), None);
    assert_eq!(find(&bytes[..17], b"a\0b\0"), None);
}

#[test]
fn a_mark_names_one_text() {
    let bytes = b"\x0c\0\0\0\x0e\0\0\0\x12\0\0\0a\0a\0b\0";
    assert_eq!(marked(bytes, b"renium\x0000000000"), Some(&bytes[12..14]));
    assert_eq!(marked(bytes, b"renium\x0000000001"), Some(&bytes[14..]));
    assert_eq!(marked(bytes, b"renium\x0000000002"), None);
    assert_eq!(marked(bytes, b"return 00000000"), None);
}
