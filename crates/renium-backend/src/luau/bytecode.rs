//! The services are one chunk of a megabyte, which the DataModel before any place, each place and each
//! test shown would compile again while somebody waits for it. Its bytecode is made once, on a thread
//! of its own, as soon as the engine has compiled anything.
//!
//! A test compiles its scripts while its copies wait for them, and a module that both have twice. The
//! same text gives the same bytecode. So the scripts of the place are compiled beside the start of a
//! test, before the copies ask for them. Headless also forgets them as a running test grows.
//!
//! The local plugins start behind the place, and each script is compiled when it is wanted: 4 MB of
//! text take most of a second. They are compiled while the place loads, and with the others for a test.
use super::language::{Text, given, lent};
use super::*;
use crate::speed::Speed;
use std::arch::asm;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::sync::Condvar;
use std::time::Instant;

mod kept;
pub(crate) mod players;

/// `Luau::compile` and how many of its first bytes can stand elsewhere.
pub type Rule = (u32, u8);
/// The engine's options, with a rest of the frame they lie in.
type Options = [usize; 24];
type Compile = unsafe extern "C-unwind" fn(
    *mut Text,
    *const Text,
    *const Options,
    *const Options,
    usize,
) -> *mut Text;

/// How the engine has a script compiled: what it says besides the text, and how its thread
/// calculates.
#[derive(Clone, Copy)]
struct How {
    options: Options,
    parse: Options,
    encoder: usize,
    mxcsr: u32,
}

/// A text's hash and length.
type Key = (u64, usize);

static COMPILE: AtomicUsize = AtomicUsize::new(0);
static BYTECODE: OnceLock<Text> = OnceLock::new();
static HOW: Mutex<Option<How>> = Mutex::new(None);
static SCRIPTS: Mutex<BTreeMap<Key, Arc<[u8]>>> = Mutex::new(BTreeMap::new());
/// Scripts that a thread compiles, whichever it is.
static BUSY: Mutex<Vec<Key>> = Mutex::new(Vec::new());
static DONE: Condvar = Condvar::new();
/// Image and release digest. Several Studio versions can share the user's cache.
static IMAGE: OnceLock<(Range<usize>, [u8; 32])> = OnceLock::new();
static GENERATION: AtomicUsize = AtomicUsize::new(0);
/// A place opens, and its plugins are not compiled yet.
static OPENING: AtomicBool = AtomicBool::new(false);

pub fn install(base: usize, rule: Option<Rule>, release: [u8; 32]) {
    if let (Some((at, n)), true) = (
        rule,
        Speed::ServiceBytecode.on() || Speed::TestBytecode.on() || Speed::PluginBytecode.on(),
    ) {
        let hook = compile as *const () as usize;
        // SAFETY: the headers of the mapped host image; prep found the function and its bytes, and
        // nothing has been compiled yet.
        unsafe {
            let headers = base + *((base + 0x3c) as *const u32) as usize;
            let size = *((headers + 0x50) as *const u32) as usize;
            let _ = IMAGE.set((base..base + size, release));
            crate::frame::detour(base + at as usize, n.into(), hook, &COMPILE);
        }
    }
}

fn own() -> Compile {
    // SAFETY: the detour's copy of the engine's function.
    unsafe { std::mem::transmute(COMPILE.load(Acquire)) }
}

/// The text of a long MSVC `std::string`.
unsafe fn long<'a>(text: *const Text) -> &'a [u8] {
    unsafe { std::slice::from_raw_parts((*text)[0] as *const u8, (*text)[2]) }
}

impl How {
    /// `text`, which ends with a zero, on a thread of ours.
    fn compile(&self, text: &str) -> Text {
        let mut code = Text::default();
        // SAFETY: as the engine called it; what the options point to belongs to its image.
        unsafe {
            asm!("ldmxcsr [{}]", in(reg) &self.mxcsr);
            own()(
                &mut code,
                &lent(text),
                &self.options,
                &self.parse,
                self.encoder,
            );
        }
        code
    }

    /// Besides the text only `Luau::CompileOptions` and `allowDeclarationSyntax` count. They point
    /// into the image, which each process can have elsewhere.
    fn key(&self, text: &[u8]) -> Key {
        let (image, release) = IMAGE.get().expect("installed before the compiler hook");
        let fixed = |n: usize| match image.contains(&n) {
            true => n - image.start,
            false => n,
        };
        let mut options = self.options.map(fixed);
        // The rest of this one is not set.
        options[5] = options[5] as u32 as usize;
        let mut hash = DefaultHasher::new();
        let parse = self.parse[0] as u8;
        (release, text, &options[..12], parse, fixed(self.encoder)).hash(&mut hash);
        (hash.finish(), text.len())
    }

    fn keys(&self, texts: &[String]) -> Vec<Key> {
        texts.iter().map(|text| self.key(text.as_bytes())).collect()
    }
}

/// A script that this thread compiles. Another that wants the same waits for it.
struct Turn(Key);

impl Turn {
    fn wait(key: Key) -> Self {
        let mut busy = BUSY.lock().unwrap();
        while busy.contains(&key) {
            busy = DONE.wait(busy).unwrap();
        }
        busy.push(key);
        Self(key)
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        BUSY.lock().unwrap().retain(|key| *key != self.0);
        DONE.notify_all();
    }
}

pub fn prepare() {
    submit(0, Job::CompileScripts(GENERATION.load(Relaxed)));
}

/// At Play the server is about to read the place. Only local plugins need
/// another read. An explicit PreparePlay still gets its scripts from Edit.
pub fn starting() {
    if !crate::patch::test_sources() {
        return prepare();
    }
    if let Some(how) = HOW.lock().unwrap().filter(|_| Speed::PluginBytecode.on()) {
        with_plugins(how, GENERATION.load(Relaxed), Vec::new());
    }
}

/// Compiling long runs of literal data ahead of time can keep tens of megabytes
/// for modules the game never uses. Studio still compiles them on demand.
fn worth_warming(text: &[u8]) -> bool {
    text.chunks(2048)
        .all(|c| c.len() < 2048 || c.contains(&b'\n'))
}

/// The test place has a Workspace, unlike Studio's own packages. Its classes
/// precede every property. The workers get copies before the next chunk.
pub fn source_chunk(stream: usize, name: [u8; 4], bytes: &[u8]) {
    thread_local! {
        static PLACE: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
    }
    if &name == b"INST"
        && bytes.get(4..17) == Some(b"\x09\0\0\0Workspace")
        && (crate::launch::test_server() || play_state() == renium_ipc::PlayState::Starting)
    {
        PLACE.set(Some((stream, GENERATION.load(Relaxed))));
    }
    let Some((_, generation)) = PLACE.get().filter(|(at, _)| *at == stream) else {
        return;
    };
    if &name == b"PRNT" {
        PLACE.set(None);
    } else if &name == b"PROP" && bytes.len() >= 4096 {
        let mut texts = Vec::new();
        plugin_texts::sources(bytes, |s| {
            if (4096..1_048_576).contains(&s.len()) && worth_warming(s) {
                texts.extend(String::from_utf8(s.to_vec()));
            }
        });
        if !texts.is_empty()
            && let Some(how) = *HOW.lock().unwrap()
        {
            // Studio attaches the instances while each script class has its own worker.
            work(how, generation, texts, 1);
        }
    }
}

fn take() -> BTreeMap<Key, Arc<[u8]>> {
    let mut scripts = SCRIPTS.lock().unwrap();
    GENERATION.fetch_add(1, Relaxed);
    std::mem::take(&mut *scripts)
}

pub fn clear() {
    drop(take());
}

/// Repeated edits in a test can leave a compilation per version until Stop.
/// Free them off the frame thread and outside the compiler lock.
pub(super) fn trim() {
    let old = take();
    if !old.is_empty() {
        let _ = std::thread::Builder::new().spawn(move || drop(old));
    }
}

// A compilation already in flight must not refill the cache after Stop or a prepare timeout.
fn save(generation: usize, key: Key, code: &[u8]) {
    let mut scripts = SCRIPTS.lock().unwrap();
    if GENERATION.load(Relaxed) == generation {
        scripts.insert(key, code.into());
    }
}

/// Drops what nobody asks for any more.
fn forget(generation: usize, keys: &[Key]) {
    let mut scripts = SCRIPTS.lock().unwrap();
    if GENERATION.load(Relaxed) == generation {
        scripts.retain(|key, _| !keys.contains(key));
    }
}

/// A place is about to open.
pub fn opening() {
    OPENING.store(true, Relaxed);
    plugins();
}

/// Compiles the scripts of the plugins once the engine has shown how, and forgets them when all have
/// long started.
fn plugins() {
    let Some(how) = HOW.lock().unwrap().filter(|_| Speed::PluginBytecode.on()) else {
        return;
    };
    if !OPENING.swap(false, Relaxed) {
        return;
    }
    std::thread::spawn(move || {
        let at = std::time::Instant::now();
        let texts = plugin_texts::all();
        let keys = how.keys(&texts);
        if keys.is_empty() {
            return;
        }
        let generation = GENERATION.load(Relaxed);
        for worker in work(how, generation, texts, 4) {
            let _ = worker.join();
        }
        line(format_args!(
            "luau: {} scripts of plugins compiled in {:?}",
            keys.len(),
            at.elapsed()
        ));
        let second = std::time::Duration::from_secs(1);
        let open = (0..120).filter(|_| {
            std::thread::sleep(second);
            place_open()
        });
        open.take(8).count();
        if !PLAYING.load(Acquire) {
            forget(generation, &keys);
        }
    });
}

/// Compiles the scripts of the place for the test that starts, on cores that it leaves free.
pub fn ahead(l: L, generation: usize) {
    if GENERATION.load(Relaxed) != generation {
        return;
    }
    let Some(how) = HOW.lock().unwrap().filter(|_| Speed::TestBytecode.on()) else {
        return;
    };
    let mut texts = Vec::new();
    let selective = crate::patch::test_sources();
    let found = run(l, |t| {
        let s = S(t);
        let scripts = s.method(s.global(c"game"), c"QueryDescendants", 1, |s| {
            s.str("LuaSourceContainer");
            1
        });
        for i in 1..=unsafe { (api().objlen)(t, scripts) } {
            unsafe { (api().rawgeti)(t, scripts, i) };
            let text = bytes(s, s.field(s.top(), c"Source"));
            if !selective || worth_warming(text) {
                texts.push(String::from_utf8_lossy(text).into_owned());
            }
            s.truncate(scripts);
        }
    });
    line(format_args!(
        "luau: {} scripts to compile for the test, {found:?}",
        texts.len()
    ));
    with_plugins(how, generation, texts);
}

fn with_plugins(how: How, generation: usize, mut texts: Vec<String>) {
    std::thread::spawn(move || {
        let plugins = match Speed::PluginBytecode.on() {
            true => plugin_texts::all(),
            false => Vec::new(),
        };
        let keys = how.keys(&plugins);
        texts.extend(plugins);
        work(how, generation, texts, 4);
        if keys.is_empty() {
            return;
        }
        // Both copies have long started their plugins by then.
        std::thread::sleep(std::time::Duration::from_secs(30));
        forget(generation, &keys);
    });
}

/// Compiles all of these, the longest first.
fn work(
    how: How,
    generation: usize,
    mut texts: Vec<String>,
    limit: usize,
) -> Vec<std::thread::JoinHandle<()>> {
    texts.sort_unstable_by_key(String::len);
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get() / 2)
        .min(limit)
        .min(texts.len());
    let texts = Arc::new(Mutex::new(texts));
    let worker = |_| {
        let texts = texts.clone();
        std::thread::spawn(move || {
            let next = || texts.lock().unwrap().pop();
            while let Some(mut text) = next() {
                if GENERATION.load(Relaxed) != generation {
                    break;
                }
                let key = how.key(text.as_bytes());
                let _turn = Turn::wait(key);
                if SCRIPTS.lock().unwrap().contains_key(&key) || kept::there(key) {
                    continue;
                }
                // The compiler borrows a terminated string. One byte needn't double a large plugin.
                text.reserve_exact(1);
                text.push('\0');
                let at = Instant::now();
                let code = how.compile(&text);
                if code[3] > 15 {
                    // SAFETY: the engine's own text, of which nobody else knows.
                    unsafe {
                        if !kept::keep(key, long(&code), at.elapsed()) {
                            save(generation, key, long(&code));
                        }
                        members::free(code[0], code[3] + 1);
                    }
                }
            }
        })
    };
    (0..workers).map(worker).collect()
}

unsafe extern "C-unwind" fn compile(
    out: *mut Text,
    source: *const Text,
    options: *const Options,
    parse: *const Options,
    encoder: usize,
) -> *mut Text {
    static STARTED: AtomicBool = AtomicBool::new(false);
    unsafe {
        let mut how = How {
            options: *options,
            parse: *parse,
            encoder,
            mxcsr: 0,
        };
        asm!("stmxcsr [{}]", in(reg) &mut how.mxcsr);
        *HOW.lock().unwrap() = Some(how);
        plugins();
        if Speed::ServiceBytecode.on() && !STARTED.swap(true, Relaxed) {
            std::thread::spawn(move || {
                let at = std::time::Instant::now();
                let _ = BYTECODE.set(how.compile(&format!("{}\0", services())));
                line(format_args!(
                    "luau: services compiled in {:?}",
                    at.elapsed()
                ));
            });
        }
        let engine = || own()(out, source, options, parse, encoder);
        if (*source)[3] < 16 {
            return engine();
        }
        let text = long(source);
        if STARTED.load(Relaxed) && text == services().as_bytes() {
            *out = given(long(BYTECODE.wait()));
            return out;
        }
        let generation = GENERATION.load(Relaxed);
        if player()
            && let Some(code) = players::find(&how, text)
        {
            *out = code;
            return out;
        }
        // A headless command includes its request id. Its bytecode can never serve the next one.
        let test = PLAYING.load(Acquire) && Speed::TestBytecode.on();
        let kept = kept::long((0, text.len()));
        if !test && !kept && SCRIPTS.lock().unwrap().is_empty()
            || text.starts_with(renium_ipc::HEADLESS_COMMAND.as_bytes())
        {
            return engine();
        }
        let key = how.key(text);
        let _turn = Turn::wait(key);
        let code = SCRIPTS.lock().unwrap().get(&key).cloned();
        if let Some(code) = code {
            *out = given(&code);
            return out;
        }
        if let Some(code) = kept::find(key) {
            *out = given(&code);
            return out;
        }
        let at = Instant::now();
        engine();
        if (*out)[3] > 15 && !kept::keep(key, long(out), at.elapsed()) && test {
            save(generation, key, long(out));
        }
        out
    }
}

#[test]
fn cancelling_prepare_drops_finished_and_pending_scripts() {
    let generation = GENERATION.load(Relaxed);
    save(generation, (1, 1), b"a");
    crate::patch::expect(0);
    save(generation, (2, 1), b"b");
    assert!(SCRIPTS.lock().unwrap().is_empty());
    let generation = GENERATION.load(Relaxed);
    save(generation, (3, 1), b"c");
    save(generation, (4, 1), b"d");
    forget(generation, &[(3, 1)]);
    forget(generation + 1, &[(4, 1)]);
    assert!(SCRIPTS.lock().unwrap().keys().eq(&[(4, 1)]));
    clear();
}
