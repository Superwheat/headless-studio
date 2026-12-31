//! Saving a place as text, a `.rbxlx` file.
//!
//! Studio makes an element for every object, property and value of the place, and only then writes
//! them, each character through a C++ stream. To see that the file is good it reads that back the
//! same way. For 45,000 parts this took six seconds or more, and over 450 MB meanwhile. Here Studio
//! writes an object as soon as its element is there and lets go of what it wrote. The functions that
//! write are still its own.
use crate::{frame, fs, speed::Speed};
use std::io::{Read, Write as _};
use std::sync::atomic::{AtomicUsize, Ordering::*};
use std::sync::{Mutex, OnceLock};

/// See `PlaceText` in renium-prep.
#[derive(Clone, Copy, serde::Deserialize)]
pub struct Rule {
    #[serde(default)]
    extra: bool,
    root_copy: Option<usize>,
    tree: usize,
    write: usize,
    children: usize,
    stream: usize,
    open: usize,
    element: usize,
    shared: usize,
    close: usize,
    char: (usize, usize),
    drop: usize,
    linked: usize,
    check: (usize, usize),
}

type Tree = unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize, u32) -> usize;
type TreeMore = unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize, u32, u32) -> usize;
type Write = unsafe extern "C-unwind" fn(usize, usize, usize, usize) -> usize;
type Children = unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize, usize, u32) -> usize;
type ChildrenMore =
    unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize, usize, u32, usize) -> usize;
type Part = unsafe extern "C-unwind" fn(usize, usize, i32);
type Char = unsafe extern "C-unwind" fn(usize, u8) -> usize;

static RULE: OnceLock<(usize, Rule)> = OnceLock::new();
static TREE: AtomicUsize = AtomicUsize::new(0);
static WRITE: AtomicUsize = AtomicUsize::new(0);
static CHILDREN: AtomicUsize = AtomicUsize::new(0);
static CHAR: AtomicUsize = AtomicUsize::new(0);
static CHECK: AtomicUsize = AtomicUsize::new(0);

/// Trees that Studio asked for and has not written yet. Save the arguments
/// until the writer is ready to consume the tree.
static ASKED: Mutex<Vec<Request>> = Mutex::new(Vec::new());
/// Places that are being written: Studio's `links`, one for each, the writer, and the depth of the
/// element that gets its children now.
static WRITTEN: Mutex<Vec<(usize, usize, i32)>> = Mutex::new(Vec::new());

pub fn install(base: usize, rule: Rule) {
    if !Speed::PlaceText.on() {
        return;
    }
    let _ = RULE.set((base, rule));
    // SAFETY: calls and functions located by prep for this image, the latter with their prologues;
    // no place is open yet.
    unsafe {
        if let Some(at) = rule.root_copy.filter(|_| crate::headless::no_shell()) {
            // Skip just the second allocation. RAX still holds the original root.
            // Studio copies it onto itself and initializes its other registers as usual.
            crate::net::patch_code(base + at + 3, &[0x90; 5]);
        }
        let (build, append) = if rule.extra {
            (
                tree_more as TreeMore as usize,
                children_more as ChildrenMore as usize,
            )
        } else {
            (tree as Tree as usize, children as Children as usize)
        };
        frame::redirect_call(base, base + rule.tree, build, &TREE);
        frame::redirect_call(base, base + rule.write, write as Write as usize, &WRITE);
        frame::redirect_call(base, base + rule.children, append, &CHILDREN);
        frame::detour(
            base + rule.char.0,
            rule.char.1,
            char as Char as usize,
            &CHAR,
        );
        let hook = check as Write as usize;
        frame::detour(base + rule.check.0, rule.check.1, hook, &CHECK);
    }
}

unsafe fn word(at: usize) -> usize {
    unsafe { *(at as *const usize) }
}

/// Studio's parts of the writer, for one place.
#[derive(Clone, Copy)]
struct Writer(usize, &'static (usize, Rule));

impl Writer {
    unsafe fn part(self, at: usize, element: usize, depth: i32) {
        unsafe { std::mem::transmute::<usize, Part>(self.1.0 + at)(self.0, element, depth) }
    }

    unsafe fn line(self) {
        unsafe { char(word(self.0 + self.1.1.stream), b'\n') };
    }

    /// Write the elements in this one, whether there are any.
    unsafe fn inner(self, element: usize, depth: i32) -> bool {
        unsafe {
            let write = std::mem::transmute::<
                usize,
                unsafe extern "C-unwind" fn(usize, usize, i32, usize),
            >(self.1.0 + self.1.1.element);
            let first = word(element + 8);
            let mut child = first;
            while child != 0 {
                self.line();
                write(self.0, child, depth + 1, 0);
                child = word(child);
            }
            first != 0
        }
    }

    /// Delete the elements in this one, whether there were any.
    unsafe fn empty(self, element: usize) -> bool {
        unsafe {
            let drop = std::mem::transmute::<usize, unsafe extern "C-unwind" fn(usize, u32)>(
                self.1.0 + self.1.1.drop,
            );
            let mut child = word(element + 8);
            let any = child != 0;
            // Its first and its last.
            ((element + 8) as *mut [usize; 2]).write([0; 2]);
            while child != 0 {
                let next = word(child);
                drop(child, 1);
                child = next;
            }
            any
        }
    }
}

struct Request {
    args: [usize; 5],
    flags: u32,
    extra: u32,
}

impl Request {
    unsafe fn build(self) -> usize {
        let [place, root, kind, shared, links] = self.args;
        let call = TREE.load(Relaxed);
        // SAFETY: the preparer checked both call signatures together.
        unsafe {
            if RULE.get().unwrap().1.extra {
                std::mem::transmute::<usize, TreeMore>(call)(
                    place, root, kind, shared, links, self.flags, self.extra,
                )
            } else {
                std::mem::transmute::<usize, Tree>(call)(
                    place, root, kind, shared, links, self.flags,
                )
            }
        }
    }
}

unsafe extern "C-unwind" fn tree(
    place: usize,
    root: usize,
    kind: usize,
    shared: usize,
    links: usize,
    flags: u32,
) -> usize {
    unsafe { tree_more(place, root, kind, shared, links, flags, 0) }
}

/// Studio wants all elements, to write them next: nothing yet.
unsafe extern "C-unwind" fn tree_more(
    place: usize,
    root: usize,
    kind: usize,
    shared: usize,
    links: usize,
    flags: u32,
    extra: u32,
) -> usize {
    let (base, rule) = RULE.get().unwrap();
    let asked = Request {
        args: [place, root, kind, shared, links],
        flags,
        extra,
    };
    // One is left where Studio gave up in between, and the next root can have its place.
    ASKED.lock().unwrap().retain(|a| a.args[1] != root);
    // SAFETY: Studio's own functions, as they were called.
    unsafe {
        if std::mem::transmute::<usize, unsafe extern "C-unwind" fn() -> bool>(base + rule.linked)()
        {
            return asked.build();
        }
    }
    ASKED.lock().unwrap().push(asked);
    0
}

/// Taken out again also when Studio gives up with an exception.
struct Entry(usize);

impl Drop for Entry {
    fn drop(&mut self) {
        WRITTEN.lock().unwrap().retain(|w| w.0 != self.0);
    }
}

/// Studio's own steps for the root, with the elements made in between.
unsafe extern "C-unwind" fn write(
    writer: usize,
    root: usize,
    shared: usize,
    links: usize,
) -> usize {
    let asked = {
        let mut asked = ASKED.lock().unwrap();
        let at = asked.iter().position(|a| a.args[1] == root);
        at.map(|at| asked.swap_remove(at))
    };
    // SAFETY: Studio's own functions and arguments.
    unsafe {
        let Some(asked) = asked else {
            return std::mem::transmute::<usize, Write>(WRITE.load(Relaxed))(
                writer, root, shared, links,
            );
        };
        let rule = RULE.get().unwrap();
        let w = Writer(writer, rule);
        w.part(rule.1.open, root, 0);
        w.inner(root, 0);
        WRITTEN.lock().unwrap().push((asked.args[4], writer, 0));
        let entry = Entry(asked.args[4]);
        asked.build();
        drop(entry);
        if word(root + 8) != 0 {
            w.line();
        }
        if shared != 0 {
            std::mem::transmute::<usize, unsafe extern "C-unwind" fn(usize, usize)>(
                rule.0 + rule.1.shared,
            )(writer, shared);
        }
        w.part(rule.1.close, root, 0);
    }
    0
}

unsafe extern "C-unwind" fn children(
    object: usize,
    element: usize,
    filter: usize,
    kind: usize,
    shared: usize,
    links: usize,
    flags: u32,
) -> usize {
    unsafe { children_more(object, element, filter, kind, shared, links, flags, 0) }
}

/// An object's element has everything but the objects in it: write it, then them.
unsafe extern "C-unwind" fn children_more(
    object: usize,
    element: usize,
    filter: usize,
    kind: usize,
    shared: usize,
    links: usize,
    flags: u32,
    extra: usize,
) -> usize {
    let at = |to: i32| {
        let mut written = WRITTEN.lock().unwrap();
        let w = written.iter_mut().find(|w| w.0 == links)?;
        w.2 += to;
        Some((w.1, w.2))
    };
    // SAFETY: Studio's own functions and arguments.
    unsafe {
        let rule = RULE.get().unwrap();
        let call = CHILDREN.load(Relaxed);
        let own = || {
            if rule.1.extra {
                std::mem::transmute::<usize, ChildrenMore>(call)(
                    object, element, filter, kind, shared, links, flags, extra,
                )
            } else {
                std::mem::transmute::<usize, Children>(call)(
                    object, element, filter, kind, shared, links, flags,
                )
            }
        };
        let Some((writer, depth)) = at(1) else {
            return own();
        };
        let w = Writer(writer, rule);
        w.line();
        w.part(rule.1.open, element, depth);
        let any = w.inner(element, depth);
        w.empty(element);
        own();
        at(-1);
        let any = w.empty(element) || any;
        if any {
            w.line();
        }
        w.part(rule.1.close, element, if any { depth } else { 0 });
    }
    0
}

/// `stream << c`. A `std::stringbuf` with room takes it here, which is all that the standard asks for
/// if the stream is good, not tied to another, has no width to fill and is not flushed each time.
unsafe extern "C-unwind" fn char(stream: usize, c: u8) -> usize {
    // SAFETY: a stream of the C++ runtime, whose layout has been the same since 2015.
    unsafe {
        let ios = stream.wrapping_add_signed(*((word(stream) + 4) as *const i32) as isize);
        let buffer = word(ios + 0x48);
        if buffer != 0
            && *((ios + 0x10) as *const u32) == 0
            && *((ios + 0x18) as *const u32) & 2 == 0
            && word(ios + 0x28) == 0
            && word(ios + 0x50) == 0
            // It keeps the ends of its room itself, unlike one for a file.
            && word(buffer + 0x20) == buffer + 0x10
        {
            let (next, left) = ((buffer + 0x30) as *mut *mut u8, (buffer + 0x4C) as *mut i32);
            if !(*next).is_null() && *left > 0 {
                **next = c;
                *next = (*next).add(1);
                *left -= 1;
                return stream;
            }
        }
        std::mem::transmute::<usize, Char>(CHAR.load(Relaxed))(stream, c)
    }
}

/// What a `std::stringstream` for writing holds.
///
/// # Safety
/// `stream` is one, and nothing writes to it as long as the bytes are used.
unsafe fn held<'a>(stream: usize) -> Option<&'a [u8]> {
    unsafe {
        let buffer = stream + 0x18;
        let first = word(buffer + 0x10);
        let end = word(buffer + 0x30).max(word(buffer + 0x68));
        (word(buffer + 0x20) == buffer + 0x10 && first != 0 && end >= first)
            .then(|| std::slice::from_raw_parts(first as *const u8, end - first))
    }
}

/// Write a file, and read it to see that it has the text.
fn keep(path: &str, text: &[u8], read: bool) -> std::io::Result<bool> {
    fs::open(path, true)?.write_all(text)?;
    if !read {
        return Ok(true);
    }
    let mut file = fs::open(path, false)?;
    let mut block = vec![0; 1 << 20];
    for part in text.chunks(block.len()) {
        file.read_exact(&mut block[..part.len()])?;
        if block[..part.len()] != *part {
            return Ok(false);
        }
    }
    Ok(file.read(&mut block)? == 0)
}

/// Whatever goes wrong, Studio does it all once more and says what it is.
unsafe extern "C-unwind" fn check(error: usize, text: usize, path: usize, read: usize) -> usize {
    // SAFETY: Studio's own function and arguments; `error` is room for a `std::optional<std::string>`.
    unsafe {
        let name = crate::qt::borrowed(path as _);
        // A name that is no proper text would become another one here.
        let kept = |text: &[u8]| {
            !name.contains(char::REPLACEMENT_CHARACTER)
                && keep(&name, text, read as u8 != 0).unwrap_or(false)
        };
        if held(text).is_some_and(kept) {
            *((error + 0x20) as *mut u8) = 0;
            return error;
        }
        std::mem::transmute::<usize, Write>(CHECK.load(Relaxed))(error, text, path, read)
    }
}
