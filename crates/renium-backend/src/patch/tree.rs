//! Studio's own scripts, 58,000 with their folders, take 30 MB in each copy of a place that a test
//! runs, though a server uses a fifth of them.
//!
//! `renium-prep` has taken their file apart (patch_tree.rs there). A copy starts without what is in the
//! packages; the engine's own reader adds a package's contents when something first looks into it.
//! Until then the package has a list of children of its own kind, an empty one whose address says
//! which package it is. All that a script can ask about children looks here first, and so does the
//! engine where it asks for a child by name.
use super::text;
use memmap2::Mmap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::*};
use std::sync::{Mutex, OnceLock};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};

/// `PatchTree` in `renium-prep` describes them.
#[derive(serde::Deserialize, Clone, Copy)]
pub struct Rules {
    look: [[u32; 2]; 13],
    tells: [u32; 3],
    read: u32,
    counts: [u32; 3],
    own: u32,
    may: u32,
    children: u32,
    context: u32,
    hidden: [u32; 3],
    hidden_bits: u64,
}

struct Tree {
    base: usize,
    rules: Rules,
    pack: Mmap,
    /// The lists of children of the packages that wait, `std::vector`s: one for each part.
    waiting: &'static [[usize; 3]],
    /// Studio's packages requested while a player's interface loaded.
    hot: Vec<AtomicBool>,
    /// Where to keep that list if Studio's patch differs from the one we measured.
    profile: Option<PathBuf>,
}

static TREE: OnceLock<Tree> = OnceLock::new();
static CHANGED: AtomicBool = AtomicBool::new(false);

/// A separate player and an editor opened later can prepare these packages on their first run.
pub(crate) fn remember() {
    if !CHANGED.swap(false, Relaxed) {
        return;
    }
    let tree = TREE.get().unwrap();
    let Some(path) = &tree.profile else { return };
    std::thread::spawn(move || -> std::io::Result<()> {
        let mut bytes = tree.pack[tree.pack.len() - 16..].to_vec();
        bytes.extend(tree.hot.iter().map(|hot| u8::from(hot.load(Relaxed))));
        let folder = path.parent().unwrap();
        std::fs::create_dir_all(folder)?;
        let mut out = tempfile::NamedTempFile::new_in(folder)?;
        out.write_all(&bytes)?;
        out.into_temp_path().persist(path)?;
        Ok(())
    });
}

/// Where `Tree::waiting` is and how long, and `Rules::children`.
static WAITING: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static CHILDREN: AtomicUsize = AtomicUsize::new(0);
/// The control block that they share: no function to call, as its count never gets to zero.
static CONTROL: Control = Control(0, AtomicU32::new(1 << 30), AtomicU32::new(1));
#[repr(C)]
struct Control(usize, AtomicU32, AtomicU32);

/// The packages that are being read, with their contexts, and how many. One place has one at a time.
static READING: Mutex<Vec<[usize; 2]>> = Mutex::new(Vec::new());
static MANY: AtomicUsize = AtomicUsize::new(0);
/// Another worker may be reading a whole patch at the same time. Its signals and count still apply.
static PACKAGE: crate::task::Local<()> = crate::task::Local::new();
/// `stream`s without a use.
static STREAMS: Mutex<Vec<[usize; 3]>> = Mutex::new(Vec::new());

static NEXT: [AtomicUsize; 13] = [const { AtomicUsize::new(0) }; 13];
static TELL: AtomicUsize = AtomicUsize::new(0);
static COUNT: AtomicUsize = AtomicUsize::new(0);

pub fn install(base: usize, rules: &Rules) {
    let Some(pack) = text::open("patch-tree.pack") else {
        return;
    };
    let parts = word(&pack, 4);
    // The file from `remember` for a blank place. One byte per package after the patch stamp.
    let blank = include_bytes!("player-packages.bin").as_slice();
    let fits = |data: &[u8]| data.len() == parts + 16 && pack.ends_with(&data[..16]);
    let profile = std::env::var_os("LOCALAPPDATA")
        .filter(|_| !fits(blank) && crate::speed::Speed::PatchClient.on())
        .map(|home| PathBuf::from(home).join(r"ReniumStudio\player-packages"));
    let saved = profile.as_ref().and_then(|path| std::fs::read(path).ok());
    let last = saved.as_deref().unwrap_or(blank);
    let flags = if fits(last) { &last[16..] } else { &[] };
    let tree = Tree {
        base,
        rules: *rules,
        waiting: vec![[0; 3]; parts].leak(),
        hot: (0..parts)
            .map(|n| AtomicBool::new(flags.get(n) == Some(&1)))
            .collect(),
        profile,
        pack,
    };
    CHILDREN.store(rules.children as usize, Relaxed);
    WAITING[0].store(tree.waiting.as_ptr() as usize, Relaxed);
    WAITING[1].store(size_of_val(tree.waiting), Relaxed);
    let _ = TREE.set(tree);
    let hooks = [
        look::<0, 0, ITS_OWN>,
        look::<1, 0, ITS_OWN>,
        look::<2, 2, LISTED>,
        look::<3, 0, ITS_OWN>,
        look::<4, 0, OF_CLASS>,
        look::<5, 0, ITS_OWN>,
        look::<6, 0, ITS_OWN>,
        look::<7, 1, ITS_OWN>,
        look::<8, 0, ALL>,
        look::<9, 0, ALL>,
        look::<10, 0, SEEN>,
        look::<11, 0, SEEN>,
        look::<12, 0, OWN_LIST>,
    ];
    // SAFETY: functions of the mapped host image, their prologues and calls, per the manifest; the engine
    // runs no scripts yet.
    unsafe {
        for (([at, n], hook), next) in rules.look.into_iter().zip(hooks).zip(&NEXT) {
            let hook = hook as *const () as usize;
            crate::frame::detour(base + at as usize, n as usize, hook, next);
        }
        for at in rules.tells {
            let hook = tell as *const () as usize;
            crate::frame::redirect_call(base, base + at as usize, hook, &TELL);
        }
        let [a, b, prologue] = rules.counts.map(|n| n as usize);
        let hook = count as *const () as usize;
        crate::frame::redirect_from(base, &[base + a, base + b], prologue, hook, &COUNT);
    }
}

/// The engine tells Roblox of each model with hashes of scripts, twice, which took a third of the time
/// for a package. The patch itself counts as one, like in ordinary Studio.
unsafe extern "C-unwind" fn count(counter: usize) {
    if !PACKAGE.there() {
        // SAFETY: the engine's own function and argument.
        unsafe {
            std::mem::transmute::<usize, unsafe extern "C-unwind" fn(usize)>(COUNT.load(Relaxed))(
                counter,
            )
        }
    }
}

fn word(bytes: &[u8], at: usize) -> usize {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize
}

/// A chunk of the file in a copy that starts.
pub enum Chunk {
    Same,
    /// All that it has is in packages.
    Gone,
    Part(&'static [u8]),
}

/// Whether the packages belong to the patch that `text.rs` has just recognized.
pub fn fits() -> bool {
    TREE.get()
        .is_some_and(|t| text::stamp().is_some_and(|stamp| t.pack.ends_with(&stamp)))
}

pub fn chunk(n: usize) -> Chunk {
    let pack = &TREE.get().unwrap().pack;
    if n >= word(pack, 0) {
        return Chunk::Same;
    }
    let [at, len] = [8, 12].map(|i| word(pack, 8 * n + i));
    match at {
        0 => Chunk::Same,
        1 => Chunk::Gone,
        _ => Chunk::Part(&pack[at..at + len]),
    }
}

/// Have the packages of a new copy wait. False if it is not the tree that `renium-prep` saw.
///
/// # Safety
/// `root` is the instance that the engine has read from `chunk`s, and nobody else has it.
pub unsafe fn wait(root: usize, warm: bool) -> bool {
    let tree = TREE.get().unwrap();
    let part = Part::new(tree, 0);
    let mut all = Walk(0, part.packages);
    // SAFETY: as the caller says.
    unsafe { all.instance(tree, root) };
    if all.0 != part.len || !all.1.is_empty() {
        return false;
    }
    if warm {
        // SAFETY: the tree matches the pack and still belongs to this worker alone.
        unsafe { prepare(tree, root) };
    }
    true
}

/// Stop as soon as Studio takes the last copy. The rest will be read on demand as usual.
unsafe fn prepare(tree: &Tree, at: usize) -> bool {
    // SAFETY: an instance of the worker's own tree. Reading a package adds only its children.
    unsafe {
        if let Some(n) = part(at) {
            if !tree.hot[n].load(Relaxed) {
                return true;
            }
            if !super::preparing_client() {
                return false;
            }
            fetch(at, true);
        }
        children(at).iter().all(|[child, _]| prepare(tree, *child))
    }
}

struct Part {
    model: [usize; 2],
    /// Which instances are packages, in the order of the tree, and their parts.
    packages: &'static [u8],
    len: usize,
}

impl Part {
    fn new(tree: &'static Tree, n: usize) -> Self {
        let pack = &tree.pack;
        let at = 8 + 8 * word(pack, 0) + 20 * n;
        let [model, size, packages, many, len] = [0, 4, 8, 12, 16].map(|i| word(pack, at + i));
        Self {
            model: [pack.as_ptr() as usize + model, size],
            packages: &pack[packages..packages + 8 * many],
            len,
        }
    }
}

/// How many instances are behind, and the packages ahead.
struct Walk(usize, &'static [u8]);

impl Walk {
    unsafe fn instance(&mut self, tree: &Tree, at: usize) {
        let own = self.0;
        self.0 += 1;
        // SAFETY: a live instance.
        unsafe {
            if !self.1.is_empty() && word(self.1, 0) == own {
                let list = (at + tree.rules.children as usize) as *mut [usize; 2];
                if (*list) != [0; 2] {
                    return;
                }
                CONTROL.1.fetch_add(1, Relaxed);
                let waiting = &raw const tree.waiting[word(self.1, 4)];
                *list = [waiting as usize, &raw const CONTROL as usize];
                self.1 = &self.1[8..];
            } else {
                for [child, _] in children(at) {
                    self.instance(tree, *child);
                }
            }
        }
    }
}

/// The `shared_ptr`s to an instance's children.
unsafe fn children<'a>(at: usize) -> &'a [[usize; 2]] {
    // SAFETY: a live instance that nobody changes.
    unsafe {
        let list = *((at + CHILDREN.load(Relaxed)) as *const *const [*const [usize; 2]; 2]);
        if list.is_null() || (*list)[0].is_null() {
            return &[];
        }
        let [from, to] = *list;
        std::slice::from_raw_parts(from, to.offset_from_unsigned(from))
    }
}

/// How far a function looks: at an instance's children, at all below that the running script may see,
/// or at all below.
const ITS_OWN: u8 = 0;
const SEEN: u8 = 1;
const ALL: u8 = 2;
/// At its children of the class whose name is the third argument. The second is where the first goes.
const OF_CLASS: u8 = 3;
/// At its children, for a list that began further up. That goes without what waits where only
/// Roblox's scripts may look: one of them asks for the whole game when a player begins, to find
/// microphones, and a package has only folders and modules.
const LISTED: u8 = 4;
/// At all below, for a list that begins there.
const OWN_LIST: u8 = 5;
/// The bit of `hidden` for what not even a plugin sees.
const ROBLOX: u64 = 8;

unsafe extern "C-unwind" fn look<const HOOK: usize, const ARGUMENT: usize, const FAR: u8>(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
    e: usize,
    f: usize,
) -> usize {
    type Next = unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize, usize) -> usize;
    let at = [a, b, c][ARGUMENT];
    // SAFETY: the engine's own arguments. A function with fewer does not look at the others.
    unsafe {
        if at != 0 {
            match FAR {
                OF_CLASS if lacks(at, c) => {
                    *(b as *mut [usize; 2]) = [0; 2];
                    return b;
                }
                ITS_OWN | OF_CLASS => fill(at),
                LISTED | OWN_LIST => {
                    let own = (TREE.get()).is_some_and(|t| t.hidden(at) & ROBLOX != 0);
                    match FAR {
                        LISTED if !own => fill(at),
                        OWN_LIST if own => fill_below(at, ALL),
                        _ => {}
                    }
                }
                _ => fill_below(at, FAR),
            }
        }
        std::mem::transmute::<usize, Next>(NEXT[HOOK].load(Relaxed))(a, b, c, d, e, f)
    }
}

/// What a script waits for has long been there: the package's contents only come late to memory.
unsafe extern "C-unwind" fn tell(signal: usize, instance: usize) -> usize {
    if PACKAGE.there() {
        return 0;
    }
    type Tell = unsafe extern "C-unwind" fn(usize, usize) -> usize;
    // SAFETY: the engine's own function and arguments.
    unsafe { std::mem::transmute::<usize, Tell>(TELL.load(Relaxed))(signal, instance) }
}

/// The part that waits at an instance.
#[inline(always)]
unsafe fn part(at: usize) -> Option<usize> {
    // SAFETY: a live instance.
    let list = unsafe { *((at + CHILDREN.load(Relaxed)) as *const usize) };
    let offset = list.wrapping_sub(WAITING[0].load(Relaxed));
    (offset < WAITING[1].load(Relaxed)).then_some(offset / size_of::<[usize; 3]>())
}

#[inline(always)]
unsafe fn fill(at: usize) {
    // Another task may look while a list grows.
    if unsafe { part(at) }.is_some() || MANY.load(Relaxed) != 0 {
        unsafe { fetch(at, false) };
    }
}

/// Whether a package that waits has nothing of a class. Studio asks every folder of a place that it
/// has opened for the link of what it calls a package.
unsafe fn lacks(at: usize, class: usize) -> bool {
    // SAFETY: a live instance and a `std::string`. The model is the pack's.
    let (class, model) = unsafe {
        let (Some(n), Some(tree)) = (part(at), TREE.get()) else {
            return false;
        };
        let [len, room] = *((class + 16) as *const [usize; 2]);
        let text = if room < 16 {
            class
        } else {
            *(class as *const usize)
        };
        let [model, size] = Part::new(tree, n).model;
        (
            std::slice::from_raw_parts(text as *const u8, len),
            std::slice::from_raw_parts(model as *const u8, size),
        )
    };
    // Behind the head come the chunks of the classes: a number, and the name with its length.
    let mut chunk = &model[32..];
    while !chunk.starts_with(b"PROP") {
        if chunk.starts_with(b"INST")
            && word(chunk, 20) == class.len()
            && chunk[24..].starts_with(class)
        {
            return false;
        }
        chunk = &chunk[16 + word(chunk, 8)..];
    }
    true
}

/// Only what scripts are kept from has packages below.
unsafe fn fill_below(at: usize, far: u8) {
    let Some(tree) = TREE.get() else { return };
    // SAFETY: a live instance on a thread that may look at it.
    unsafe {
        if far == ALL && tree.hidden(at) == 0 {
            return;
        }
        fill(at);
        let may: unsafe extern "C-unwind" fn(usize) -> bool =
            std::mem::transmute(tree.base + tree.rules.may as usize);
        for [child, _] in children(at) {
            if tree.hidden(*child) != 0 && (far == ALL || may(*child)) {
                fill_below(*child, far);
            }
        }
    }
}

impl Tree {
    /// What a script needs to see an instance.
    unsafe fn hidden(&self, at: usize) -> u64 {
        let [own, class, bits] = self.rules.hidden.map(|n| n as usize);
        // SAFETY: a live instance.
        unsafe {
            u64::from(*((at + own) as *const u8))
                | *((*((at + class) as *const usize) + bits) as *const u64) & self.rules.hidden_bits
        }
    }
}

/// Ends however the engine's reader does.
struct Reading(usize, [usize; 3]);

impl Drop for Reading {
    fn drop(&mut self) {
        STREAMS.lock().unwrap().push(self.1);
        READING.lock().unwrap().retain(|r| r[1] != self.0);
        MANY.fetch_sub(1, Relaxed);
    }
}

#[cold]
unsafe fn fetch(at: usize, warm: bool) {
    type Read = unsafe extern "C-unwind" fn(
        usize,
        usize,
        usize,
        usize,
        usize,
        u32,
        usize,
        usize,
        u32,
        *const [usize; 2],
        usize,
    ) -> usize;
    type Own = unsafe extern "C-unwind" fn(*const [usize; 2], usize) -> usize;
    let Some(tree) = TREE.get().filter(|_| !text::is_reader()) else {
        return;
    };
    // SAFETY: the engine's functions and their arguments as it gives them itself. The caller
    // holds the instance's DataModel or is still making the copy, before it belongs to one.
    unsafe {
        let context = *((at + tree.rules.context as usize) as *const usize) & !7;
        if warm && context == 0 {
            return;
        }
        // Nothing is held while the engine reads: its task may wait there, and others with it.
        let n = loop {
            let mut reading = READING.lock().unwrap();
            let part = part(at);
            if let Some(n) = part
                && reading.iter().all(|r| r[0] != context)
            {
                reading.push([context, at]);
                MANY.fetch_add(1, Relaxed);
                break n;
            }
            if part.is_none() && reading.iter().all(|r| r[1] != at) {
                return;
            }
            drop(reading);
            std::thread::yield_now();
        };
        let own = STREAMS.lock().unwrap().pop();
        if !warm
            && (crate::frame::client_starting() || crate::luau::loading_client())
            && !tree.hot[n].swap(true, Relaxed)
        {
            CHANGED.store(true, Relaxed);
        }
        let reading = Reading(at, own.unwrap_or_else(|| new_stream()));
        let _text = text::reading();
        let part = Part::new(tree, n);
        let read: Read = std::mem::transmute(tree.base + tree.rules.read as usize);
        let none = [0; 2];
        let ([stream, buffer, set], [from, len]) = (reading.1, part.model);
        type Set = extern "C" fn(usize, usize, usize, usize);
        std::mem::transmute::<usize, Set>(set)(buffer, from, from, from + len);
        PACKAGE.with((), || read(context, stream, at, 0, 0, 3, 0, 0, 1, &none, 0));
        let mut all = Walk(0, part.packages);
        for child in children(at) {
            all.instance(tree, child[0]);
        }
        // Studio marks the whole tree as its own when it takes the copy.
        if !warm {
            let own: Own = std::mem::transmute(tree.base + tree.rules.own as usize);
            for child in children(at) {
                // It takes a reference of its own.
                (*((child[1] + 8) as *const AtomicU32)).fetch_add(1, Relaxed);
                own(child, 0);
            }
        }
        if all.0 != part.len || !all.1.is_empty() {
            crate::trace::line(format_args!("patch: package {n} is not what it was"));
        }
    }
}

/// A `std::istream`, its buffer, and what gives that its bytes.
unsafe fn new_stream() -> [usize; 3] {
    // SAFETY: the engine has this library loaded, and these are its functions. Both objects take less.
    unsafe {
        let library = GetModuleHandleA(c"msvcp140.dll".as_ptr().cast());
        let [buffer, stream, set] = [
            c"??0?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEAA@XZ",
            c"??0?$basic_istream@DU?$char_traits@D@std@@@std@@QEAA@PEAV?$basic_streambuf@DU?$char_traits@D@std@@@1@_N@Z",
            c"?setg@?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEAAXPEAD00@Z",
        ]
        .map(|name| GetProcAddress(library, name.as_ptr().cast()).unwrap() as usize);
        let room = vec![[0usize; 64]; 2].leak();
        let [s, b] = [&raw mut room[0], &raw mut room[1]].map(|r| r as usize);
        std::mem::transmute::<usize, extern "C" fn(usize) -> usize>(buffer)(b);
        type New = extern "C" fn(usize, usize, bool, i32) -> usize;
        std::mem::transmute::<usize, New>(stream)(s, b, false, 1);
        [s, b, set]
    }
}
