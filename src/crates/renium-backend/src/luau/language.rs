//! Studio's Luau language server: the `RBX::LSP::LuauLSPServer` each `ScriptEditorService` holds.
//! Studio's editor sends it LSP messages as C++ objects and gets every answer through the functor at
//! `REPLY`. The backend does the same for the scripts open in the shell. The server reads only the
//! fields set here. What it analyzes is `LanguageService`'s copy of the place, with a table of texts
//! to use instead of a script's `Source`: the shell's go there.
//!
//! Which scripts are open, and their texts, goes through the service: it makes the `ScriptDocument`s
//! of plugins, which point to the server's own. What a plugin does with one comes to the functor the
//! service has for its editor, and the shell does it.
use super::*;
use renium_ipc::{CompletionItem, CompletionKind as Kind, Diagnostic, DiagnosticSeverity, Message};
use renium_ipc::{ScriptHover, ScriptParameter, ScriptRow, ScriptSignature, ScriptSignatures};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

/// `LuauLSPServer`'s vftable, where the service keeps its server, the engine's `operator new`,
/// where `LanguageService` has the base for its texts, with that base's vftable, what says how
/// Studio's documentation describes a name, the getter of `StudioService.ActiveScript`, what the
/// service calls for a message of its editor, where it keeps the functor for its own, what comes
/// before the first for a request, with the vftable of a completion's, the calls with which the
/// server's constructor and the service at such a message ask for the kind of their DataModel, that
/// constructor, what lets a server follow its texts, and where it has its DataModel, the types of the
/// API and its checker.
#[derive(Clone, Copy, Deserialize)]
pub struct Rule {
    vftable: u32,
    server: u32,
    allocate: u32,
    texts: (u32, u32),
    described: (u32, u8),
    hinted: (u32, u8),
    active: (u32, u8, u32),
    dispatch: u32,
    client: u32,
    request: (u32, u32),
    #[serde(default)]
    kinds: [u32; 3],
    #[serde(default)]
    maker: u32,
    #[serde(default)]
    watch: u32,
    #[serde(default)]
    fields: [u32; 3],
    #[serde(default)]
    greeting: u32,
    #[serde(default)]
    analyze: (u32, u8),
    #[serde(default)]
    mark: u32,
    #[serde(default)]
    all: u32,
    #[serde(default)]
    changed: [u32; 3],
    #[serde(default)]
    callbacks: [(u32, u8); 2],
    #[serde(default)]
    refresh: [u32; 2],
}

/// The server's functor for what it sends: three words of data, then its operations (bit 1: the data
/// is held in place, bit 2: it needs those operations to be copied). The first operation is the call.
const REPLY: usize = 8;
type Functor = [usize; 4];
type Call = unsafe extern "C-unwind" fn(usize, *const usize, usize);
type Method = unsafe extern "C-unwind" fn(usize, *const usize, *const usize);

const INITIALIZE: usize = 3;
const CONFIGURE: usize = 5;

/// The methods of the texts' base.
const SET_TEXT: usize = 1;
const DROP_TEXT: usize = 2;
const MODULE_NAME: usize = 3;

/// An MSVC `std::string`.
pub(super) type Text = [usize; 4];

struct Doc {
    id: u64,
    version: usize,
    /// `LanguageService`'s name for the script, with a NUL.
    module: String,
    /// The text the server has.
    source: String,
    /// The analysis that ends with the next diagnostics.
    request: u64,
}

#[derive(Default)]
struct Analysis {
    /// What checks this DataModel's scripts, if it left some out.
    pending: Option<usize>,
    checked: bool,
    /// How many callbacks plugins have registered.
    callbacks: usize,
}

type Completion = (Out, [String; 2]);

#[derive(Default)]
struct State {
    /// Open documents by server and uri: the script's GUID and the kind of its DataModel.
    docs: HashMap<(usize, String), Doc>,
    /// The uri of the script in front, or nothing, with the lines on view, the caret and where the
    /// selection began.
    front: (String, [u32; 6]),
    /// The shell's request, and its kind, by the server's.
    asked: HashMap<u32, (u64, usize)>,
    next: u32,
    /// The completions of each service by their numbers, with their texts. It keeps their addresses
    /// and reads them on another thread when an answer comes.
    completions: HashMap<(usize, usize), Box<Completion>>,
    /// What it found in the scripts, by uri: line, severity, and the text Studio's Script Analysis
    /// shows.
    issues: BTreeMap<String, Vec<(u32, u32, String)>>,
    /// The request of the shell's window with them, and the scripts with others than it has.
    shown: Option<u64>,
    news: BTreeSet<String>,
    analysis: HashMap<usize, Analysis>,
    /// The settings of `rules`, as `CONFIGURE` has them from 0x10 on.
    rules: [usize; 3],
}

impl State {
    /// The window with the issues has to hear of a script.
    fn changed(&mut self, uri: &str) {
        if let Some(window) = self.shown
            && self.news.insert(uri.to_owned())
            && self.news.len() == 1
        {
            submit(
                window,
                Job::Lua {
                    name: "scriptWindow",
                    args: r#"{"kind":"Analysis","query":"changed"}"#.into(),
                    raw: Raw(Vec::new()),
                },
            );
        }
    }
}

static RULE: OnceLock<(usize, Rule)> = OnceLock::new();
static SETTINGS: OnceLock<usize> = OnceLock::new();
/// What the calls at `Rule::kinds` ask, once they come to `kind`.
static KIND: AtomicUsize = AtomicUsize::new(0);
/// How many servers are being made with the analysis.
static WITH: AtomicU32 = AtomicU32::new(0);
static STATE: std::sync::LazyLock<Mutex<State>> = std::sync::LazyLock::new(Mutex::default);

pub fn install(base: usize, rule: Option<Rule>) {
    let Some(rule) = rule else { return };
    let _ = RULE.set((base, rule));
    let hook = |(at, n): (u32, u8), ours: *const (), original: &AtomicUsize| {
        // SAFETY: the functions prep found, before the engine's own code runs.
        unsafe { crate::frame::detour(base + at as usize, n.into(), ours as usize, original) };
    };
    hook(rule.described, described as *const (), &DESCRIBED);
    hook(rule.hinted, hinted as *const (), &HINTED);
    hook((rule.active.0, rule.active.1), active as *const (), &ACTIVE);
    let [dirty, full] = rule.refresh;
    if dirty != 0 && full != 0 && crate::headless::no_shell() {
        // Incremental invalidation forgets the map but keeps the old DataModel types in
        // its arena. Let Studio retire both together at the start of its next analysis.
        // SAFETY: prep matched both callbacks and the same functor layout on the same queue.
        unsafe {
            crate::frame::replace_slots(
                base + dirty as usize,
                [base + full as usize],
                &[AtomicUsize::new(0)],
            );
        }
    }
    if rule.all != 0 && crate::speed::Speed::OpenScripts.on() {
        hook(rule.analyze, analyze as *const (), &ANALYZE);
        if crate::headless::no_shell() && rule.callbacks[0].0 != 0 {
            hook(rule.callbacks[0], register as *const (), &REGISTER);
            hook(rule.callbacks[1], deregister as *const (), &DEREGISTER);
        }
    }
    if !crate::speed::Speed::LanguageService.on() {
        return;
    }
    let slot = (base + rule.vftable as usize + CONFIGURE * 8) as *mut usize;
    let mut old = 0;
    // SAFETY: a method of the class prep checked, in the image's constant data; the protection is
    // restored.
    unsafe {
        use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
        VirtualProtect(slot.cast(), 8, PAGE_READWRITE, &mut old);
        let _ = SETTINGS.set(slot.replace(settings as *const () as usize));
        VirtualProtect(slot.cast(), 8, old, &mut old);
        if rule.maker != 0 {
            for at in rule.kinds {
                let hook = kind as *const () as usize;
                crate::frame::redirect_call(base, base + at as usize, hook, &KIND);
            }
        }
    }
    line(format_args!(
        "language: servers start with their first script"
    ));
}

/// The kind of a DataModel, for its server. A server, and the first message of Studio's hidden editor to
/// it, bring `LanguageService` along: the types of the whole API and a copy of the place's tree, made
/// while the place waits to be shown. Only the DataModel before any place, of kind 3, has a server
/// without them, so that is what they hear but for one that is made with the analysis.
#[unsafe(naked)]
unsafe extern "C-unwind" fn kind() -> u32 {
    std::arch::naked_asm!(
        "cmp dword ptr [rip + {with}], 0",
        "jne 2f",
        "mov eax, 3",
        "ret",
        "2:",
        "jmp qword ptr [rip + {own}]",
        with = sym WITH,
        own = sym KIND,
    )
}

/// Gives a server made without the analysis what that of an edited place has. Studio's hidden editor may
/// already work with it, so it stays, and takes the missing parts from a second one, which goes again.
unsafe fn add_analysis(server: usize) {
    type Make = unsafe extern "C-unwind" fn(*mut usize, usize, *const Functor);
    let (base, rule) = RULE.get().unwrap();
    let [place, types, checker] = rule.fields.map(|at| at as usize / 8);
    let own = server as *mut usize;
    let mut second = [0; 512];
    let second = second.as_mut_ptr();
    unsafe {
        let make = std::mem::transmute::<usize, Make>(base + rule.maker as usize);
        WITH.fetch_add(1, SeqCst);
        let made = Defer(|| {
            WITH.fetch_sub(1, SeqCst);
        });
        make(second, *own.add(place), &[0; 4]);
        drop(made);
        // The checker is a `shared_ptr`. Whoever finds it finds its count too.
        for part in [types, checker + 1, checker] {
            own.add(part).swap(second.add(part));
        }
        let methods = *second as *const unsafe extern "C-unwind" fn(*mut usize, usize);
        (*methods)(second, 0);
        // Of a test's DataModel nothing is checked.
        if *own.add(checker) != 0 {
            let watch = std::mem::transmute::<usize, unsafe extern "C-unwind" fn(usize)>(
                base + rule.watch as usize,
            );
            watch(server);
        }
    }
}

static REGISTER: AtomicUsize = AtomicUsize::new(0);
static DEREGISTER: AtomicUsize = AtomicUsize::new(0);

// Count successful calls only. Studio itself checks duplicate names and unknown callbacks.
unsafe extern "C-unwind" fn register(service: usize, name: usize, priority: i32, callback: usize) {
    type Register = unsafe extern "C-unwind" fn(usize, usize, i32, usize);
    unsafe {
        std::mem::transmute::<usize, Register>(REGISTER.load(Acquire))(
            service, name, priority, callback,
        );
        callbacks(service, true);
    }
}

unsafe extern "C-unwind" fn deregister(service: usize, name: usize) {
    type Deregister = unsafe extern "C-unwind" fn(usize, usize);
    unsafe {
        std::mem::transmute::<usize, Deregister>(DEREGISTER.load(Acquire))(service, name);
        callbacks(service, false);
    }
}

/// A plugin can ask for analysis before any script is opened. Let Studio check all scripts of
/// this place while it has a listener, leaving the hidden editor in charge of its own documents.
unsafe fn callbacks(service: usize, add: bool) {
    let (base, rule) = RULE.get().unwrap();
    // SAFETY: Studio owns the service and its server throughout registration.
    let server = unsafe { *((service + rule.server as usize) as *const usize) };
    if server == 0 || unsafe { *(server as *const usize) } != base + rule.vftable as usize {
        return;
    }
    let place = unsafe { *((server + rule.fields[0] as usize) as *const usize) };
    let mut state = STATE.lock().unwrap();
    let count = &mut state.analysis.entry(place).or_default().callbacks;
    if add {
        *count += 1;
    } else {
        *count = count.saturating_sub(1);
    }
}

/// `CONFIGURE`. Studio's hidden editor sends it to the server of every DataModel as it loads, and the
/// server then makes `LanguageService` too. It gets its settings with the first script opened in the
/// shell, or with Script Analysis: by then the server's answers come here.
unsafe extern "C-unwind" fn settings(server: usize, message: *const usize) {
    if let (true, Some(own)) = (unsafe { ours(server + REPLY) }, SETTINGS.get()) {
        unsafe { std::mem::transmute::<usize, Method>(*own)(server, message, std::ptr::null()) };
    }
}

static ANALYZE: AtomicUsize = AtomicUsize::new(0);

/// Checks `scripts`, a vector of names and whether each is gone. Studio does it with every script of a
/// place as soon as it is open, and keeps the types of all of them. Here it is only those that are open
/// in the shell, with what they require, until Script Analysis or a plugin asks for all of them.
/// Before the first check there is nothing to forget of one that is gone, as many are after a test, and
/// for that alone Studio would make `LanguageService`: 40 MB.
unsafe extern "C-unwind" fn analyze(analyzer: usize, scripts: *mut [usize; 3]) {
    const SIZE: usize = 0x28;
    let (base, rule) = RULE.get().unwrap();
    let [map, waits, place] = rule.changed.map(|at| analyzer + at as usize);
    // SAFETY: the analyzer's own fields, and its vector, which it owns until this returns.
    unsafe {
        let mark = std::mem::transmute::<
            usize,
            unsafe extern "C-unwind" fn(usize, *mut [usize; 2], usize) -> usize,
        >(base + rule.mark as usize);
        let [first, all, _] = *scripts;
        let (mut at, mut end) = (first, all);
        let mut state = STATE.lock().unwrap();
        let place = *(place as *const usize);
        let State {
            analysis,
            docs,
            shown,
            ..
        } = &mut *state;
        let analysis = analysis.entry(place).or_default();
        let filter = analysis.callbacks == 0 && shown.is_none();
        while at < end && filter {
            let name = In(at).text() + "\0";
            let gone = In(at + 0x20).int() != 0;
            if gone && analysis.checked || docs.values().any(|d| d.module == name) {
                at += SIZE;
                continue;
            }
            if !gone {
                mark(map, &mut [0; 2], at);
            }
            *(waits as *mut u32) -= 1;
            end -= SIZE;
            std::ptr::swap(at as *mut [u8; SIZE], end as *mut [u8; SIZE]);
        }
        if end < all {
            analysis.pending = Some(analyzer);
        }
        analysis.checked |= end > first;
        drop(state);
        if end > first {
            (*scripts)[1] = end;
            let original: unsafe extern "C-unwind" fn(usize, *mut [usize; 3]) =
                std::mem::transmute(ANALYZE.load(Acquire));
            original(analyzer, scripts);
            (*scripts)[1] = all;
        }
    }
}

/// Checks the scripts that `analyze` left out in the DataModel of `server`.
unsafe fn analyze_all(server: usize) {
    let (base, rule) = RULE.get().unwrap();
    unsafe {
        let place = *((server + rule.fields[0] as usize) as *const usize);
        let analyzer = STATE
            .lock()
            .unwrap()
            .analysis
            .get_mut(&place)
            .and_then(|a| a.pending.take());
        if let Some(analyzer) = analyzer {
            let all = std::mem::transmute::<usize, unsafe extern "C-unwind" fn(usize)>(
                base + rule.all as usize,
            );
            all(analyzer);
        }
    }
}

/// An LSP message: its type, then fields at fixed offsets.
#[derive(Default)]
struct Out([usize; 22]);

impl Out {
    fn new(kind: usize) -> Self {
        let mut out = Self([0; 22]);
        out.0[1] = kind;
        out
    }
    /// An MSVC `std::string` over `text`, which ends with a NUL and outlives the message.
    fn text(&mut self, at: usize, text: &str) {
        self.0[at / 8..][..4].copy_from_slice(&lent(text));
    }
    fn position(&mut self, at: usize, line: u32, col: u32) {
        self.0[at / 8] = line as usize | (col as usize) << 32;
    }
}

/// `text`, which ends with a NUL, for a call that only reads it.
pub(super) fn lent(text: &str) -> Text {
    let len = text.len() - 1;
    [text.as_ptr() as usize, 0, len, len.max(16)]
}

pub(crate) fn can_give() -> bool {
    RULE.get().is_some()
}

/// `text` in the engine's memory, for a call that keeps it.
pub(crate) unsafe fn given(text: &[u8]) -> Text {
    let (base, rule) = RULE.get().unwrap();
    let allocate = base + rule.allocate as usize;
    // SAFETY: the engine's `operator new`.
    unsafe { given_by(std::mem::transmute_copy(&allocate), text) }
}

/// The same from the engine's `operator new`.
pub(crate) unsafe fn given_by(
    allocate: unsafe extern "C-unwind" fn(usize) -> usize,
    text: &[u8],
) -> Text {
    let capacity = text.len().max(16);
    unsafe {
        // The standard library aligns a block of a page or more, and keeps its start before it.
        let at = if capacity + 1 < 0x1000 {
            allocate(capacity + 1)
        } else {
            let block = allocate(capacity + 1 + 0x27);
            let at = (block + 0x27) & !31;
            *((at - 8) as *mut usize) = block;
            at
        };
        std::ptr::copy_nonoverlapping(text.as_ptr(), at as *mut u8, text.len());
        *((at + text.len()) as *mut u8) = 0;
        [at, 0, text.len(), capacity]
    }
}

/// What makes `new` of `old`: its range in `old`, from and to a 0-based line and byte as
/// `Out::position` has them, and its text.
fn changed<'a>(old: &str, new: &'a str) -> ([usize; 2], &'a str) {
    let same = |a: &mut dyn Iterator<Item = (u8, u8)>| a.take_while(|(a, b)| a == b).count();
    let mut start = same(&mut old.bytes().zip(new.bytes()));
    while !old.is_char_boundary(start) {
        start -= 1;
    }
    let rest = old.len().min(new.len()) - start;
    let mut tail = same(&mut old.bytes().rev().zip(new.bytes().rev()).take(rest));
    while !old.is_char_boundary(old.len() - tail) {
        tail -= 1;
    }
    let range = [start, old.len() - tail].map(|end| {
        let line = old[..end].rfind('\n').map_or(0, |at| at + 1);
        old[..end].matches('\n').count() | (end - line) << 32
    });
    (range, &new[start..new.len() - tail])
}

/// Whether the functor at `at` is ours.
unsafe fn ours(at: usize) -> bool {
    unsafe { (*(at as *const Functor))[3] == OPS.as_ptr() as usize | 2 }
}

/// Puts ours in the place of the functor at `at`, the server's or the service's. Returns whether
/// another one was there, whose copy ours owns as long as the process runs.
unsafe fn take(at: usize, of_server: bool) -> bool {
    let functor = at as *mut Functor;
    unsafe {
        let other = !ours(at);
        if other {
            let original = Box::leak(Box::new(*functor));
            *functor = [
                original.as_ptr() as usize,
                of_server.into(),
                0,
                OPS.as_ptr() as usize | 2,
            ];
        }
        other
    }
}

/// The server of `service`, with its answers coming here.
unsafe fn server(service: usize) -> Option<usize> {
    let (base, rule) = RULE.get()?;
    unsafe {
        let held = (service + rule.server as usize) as *const usize;
        if *held == 0 || *(*held as *const usize) != base + rule.vftable as usize {
            return None;
        }
        take(service + rule.client as usize, false);
        let server = *held;
        if crate::headless::no_shell() {
            // Studio already owns the open document and handles its server's replies.
            return Some(server);
        }
        if KIND.load(Relaxed) != 0 && !ours(server + REPLY) {
            add_analysis(server);
        }
        if take(server + REPLY, true) {
            // It publishes no diagnostics before. Studio's hidden editor says it too, and is asked
            // something back: until it answers the server needs what it said, and ours would take it away.
            let waits =
                rule.greeting != 0 && *((server + rule.greeting as usize) as *const usize) != 0;
            let rules = {
                let mut state = STATE.lock().unwrap();
                state.docs.retain(|k, _| k.0 != server);
                if !waits {
                    state.asked.insert(0, (0, 1));
                }
                state.rules
            };
            if !waits {
                // The last of the four flags at 0x70 is the one Studio's editor sets besides that for
                // the server's syntax colors.
                let mut hello = Out::new(1);
                hello.text(0x18, "en-us\0");
                hello.0[14] = 1 << 24;
                call(server, INITIALIZE, hello.0.as_ptr());
            }
            configure(server, rules);
            line(format_args!(
                "language: server {server:#x} answers here, greeted already: {waits}"
            ));
        }
        Some(server)
    }
}

unsafe fn configure(server: usize, rules: [usize; 3]) {
    let mut settings = Out::new(13);
    settings.0[2..5].copy_from_slice(&rules);
    unsafe { call(server, CONFIGURE, settings.0.as_ptr()) };
}

/// `scriptRules(service, analysis, characters, lines)`: the settings "Enable Script Analysis", without
/// which the server's analyzer never starts, and from which length and count of lines on a script is
/// large. The server says nothing of what it had found, which without the analysis is not shown.
pub unsafe extern "C-unwind" fn rules(l: L) -> c_int {
    let Some((_, rule)) = RULE.get() else {
        return 0;
    };
    let s = S(l);
    let analysis = unsafe { (api().toboolean)(l, 2) } != 0;
    let [characters, lines] = [3, 4].map(|i| s.number(i) as u32 as usize);
    // Each value with a byte behind it that says it is there.
    let rules = [
        usize::from(analysis) | 1 << 8 | characters << 32,
        1 | lines << 32,
        1,
    ];
    let mut state = STATE.lock().unwrap();
    let same = std::mem::replace(&mut state.rules, rules)[0] as u8 == rules[0] as u8;
    if !same {
        for uri in Vec::from_iter(state.issues.keys().cloned()) {
            state.changed(&uri);
        }
    }
    let open: Vec<_> = (state.docs.values().map(|doc| doc.id))
        .filter(|_| !analysis)
        .collect();
    drop(state);
    // SAFETY: a live service, and its server, if it has one that answers here.
    unsafe {
        let service = *((api().topointer)(l, 1) as *const usize);
        let server = *((service + rule.server as usize) as *const usize);
        if server != 0 && ours(server + REPLY) {
            configure(server, rules);
        }
    }
    for id in open {
        let items = [].as_slice().into();
        send(0, Message::Diagnostics { id, items });
    }
    0
}

/// Give `service` a message of its script editor.
unsafe fn tell(service: usize, message: &Out) {
    let (base, rule) = RULE.get().unwrap();
    unsafe {
        let dispatch = std::mem::transmute::<usize, unsafe extern "C-unwind" fn(usize, *const usize)>(
            base + rule.dispatch as usize,
        );
        dispatch(service, message.0.as_ptr());
    }
}

/// Give `service` a completion of its script editor. It finds it by its number when the answer comes,
/// for the plugins that add to it.
unsafe fn complete(service: usize, mut message: Out, texts: [String; 2]) {
    let (base, rule) = RULE.get().unwrap();
    message.0[0] = base + rule.request.1 as usize;
    let message = {
        let mut state = STATE.lock().unwrap();
        let kept = (state.completions.entry((service, message.0[2]))).or_default();
        **kept = (message, texts);
        kept.0.0.as_ptr() as usize
    };
    unsafe {
        let request = std::mem::transmute::<
            usize,
            unsafe extern "C-unwind" fn(*const usize, *const [usize; 2]),
        >(base + rule.request.0 as usize);
        // A `shared_ptr` that owns nothing.
        request(&service, &[message, 0]);
    }
}

unsafe fn call(object: usize, slot: usize, argument: *const usize) {
    unsafe { call2(object, slot, argument, std::ptr::null()) }
}

unsafe fn call2(object: usize, slot: usize, a: *const usize, b: *const usize) {
    unsafe {
        let method = *((*(object as *const usize) + slot * 8) as *const usize);
        std::mem::transmute::<usize, Method>(method)(object, a, b);
    }
}

/// `editor(service)`: what the service has for its editor comes here. Returns whether Studio's own, hidden
/// one is there: a task of the place brings it, and it takes the place of all who listened before.
pub unsafe extern "C-unwind" fn editor(l: L) -> c_int {
    // SAFETY: a live service, and its server, if it has one.
    let there = RULE.get().is_none_or(|(_, rule)| unsafe {
        let service = *((api().topointer)(l, 1) as *const usize);
        let server = *((service + rule.server as usize) as *const usize);
        let there = server != 0 && (*((server + REPLY) as *const Functor))[3] != 0;
        if there {
            take(service + rule.client as usize, false);
        }
        there
    });
    unsafe { (api().pushboolean)(l, there.into()) };
    1
}

/// `text(service, languageService, request, id, uri, script, text)`: the script's text as the shell has
/// it now, or no text to close it. Returns whether Studio's server took it.
pub unsafe extern "C-unwind" fn text(l: L) -> c_int {
    let s = S(l);
    let object = |at| unsafe { *((api().topointer)(l, at) as *const usize) };
    let texts = RULE.get().and_then(|(base, rule)| {
        let texts = object(2) + rule.texts.0 as usize;
        // SAFETY: a base of the service, which its vftable proves.
        (unsafe { *(texts as *const usize) } == base + rule.texts.1 as usize).then_some(texts)
    });
    let service = object(1);
    let server = unsafe { server(service) };
    let (Some(server), Some(texts)) = (server, texts) else {
        unsafe { (api().pushboolean)(l, 0) };
        return 1;
    };
    let (request, id) = (s.number(3) as u64, s.number(4) as u64);
    let key = (server, s.text(5).unwrap_or_default());
    let uri = format!("{}\0", key.1);
    unsafe {
        if s.kind(7) != T_STRING {
            let closed = STATE.lock().unwrap().docs.remove(&key);
            if let Some(doc) = closed {
                let mut close = Out::new(6);
                close.text(0x10, &uri);
                tell(service, &close);
                call(texts, DROP_TEXT, lent(&doc.module).as_ptr());
            }
        } else {
            let mut module: Text = [0; 4];
            let script = object(6) as *const usize;
            call2(texts, MODULE_NAME, module.as_mut_ptr(), script);
            let source = bytes(s, 7);
            let shown = String::from_utf8_lossy(source).into_owned();
            let (version, old) = {
                let mut state = STATE.lock().unwrap();
                let doc = state.docs.entry(key).or_insert_with(|| Doc {
                    id,
                    version: 0,
                    module: In(module.as_ptr() as usize).text() + "\0",
                    source: String::new(),
                    request: 0,
                });
                if let last @ 1.. = std::mem::replace(&mut doc.request, request) {
                    SERVING.lock().unwrap().remove(&last);
                }
                doc.version += 1;
                (
                    doc.version,
                    std::mem::replace(&mut doc.source, shown.clone()),
                )
            };
            let mut given = given(source);
            call2(texts, SET_TEXT, module.as_mut_ptr(), given.as_mut_ptr());
            let mut out = Out::new(if version == 1 { 4 } else { 5 });
            out.text(0x10, &uri);
            if version == 1 {
                out.text(0x30, "luau\0");
                out.0[10] = version;
                let shown = shown + "\0";
                out.text(0x58, &shown);
                // The service makes its `ScriptDocument`, not for the command bar, with the caret
                // at the start.
                out.0[15] = 1;
                out.0[16] = 1 << 32;
                tell(service, &out);
            } else {
                // Studio's own listener for the plugins ends the engine at a change without a range.
                let (range, text) = changed(&old, &shown);
                let text = format!("{text}\0");
                let mut change = [range[0], range[1], 1, 0, 0, 0, 0];
                change[3..].copy_from_slice(&lent(&text));
                let from = change.as_ptr() as usize;
                out.0[6] = version;
                out.0[7..10].copy_from_slice(&[from, from + 0x38, from + 0x38]);
                tell(service, &out);
            }
        }
        (api().pushboolean)(l, 1);
    }
    1
}

static ACTIVE: AtomicUsize = AtomicUsize::new(0);
/// The place, its `StudioService` and the script in front, which the caller of `caret` holds.
static FRONT: Mutex<[usize; 3]> = Mutex::new([0; 3]);

/// The engine is about to destroy `place`. Its addresses are those of the next one a moment later.
pub fn gone(place: usize) {
    let mut state = STATE.lock().unwrap();
    state.analysis.remove(&place);
    let mut front = FRONT.lock().unwrap();
    if front[0] == place {
        *front = [0; 3];
        state.front = Default::default();
    }
}

/// `StudioService.ActiveScript`, which Studio's own editor knows, by a part of the service.
unsafe extern "C-unwind" fn active(part: usize) -> usize {
    let [_, service, script] = *FRONT.lock().unwrap();
    if part == service + RULE.get().map_or(0, |r| r.1.active.2 as usize) {
        return script;
    }
    // SAFETY: a call of the engine, passed on.
    unsafe {
        let original: unsafe extern "C-unwind" fn(usize) -> usize =
            std::mem::transmute(ACTIVE.load(Acquire));
        original(part)
    }
}

/// `caret(service, uri, studio, script, first, last, line, column, line, column)`: the script in
/// front, or "" and nil for none, with the lines on view, its caret and where the selection began,
/// all 1-based. Plugins ask for them.
pub unsafe extern "C-unwind" fn caret(l: L) -> c_int {
    let s = S(l);
    let service = unsafe { *((api().topointer)(l, 1) as *const usize) };
    let Some(server) = (unsafe { server(service) }) else {
        return 0;
    };
    // SAFETY: the DataModel of a live server.
    let place = unsafe { *((server + RULE.get().unwrap().1.fields[0] as usize) as *const usize) };
    let instance = |i| unsafe { *((api().topointer)(l, i) as *const usize) };
    let script = (s.kind(4) == T_USERDATA).then(|| instance(4));
    *FRONT.lock().unwrap() = [place, instance(3), script.unwrap_or(0)];
    let uri = s.text(2).unwrap_or_default();
    let [first, last, a, b, c, d] =
        std::array::from_fn(|i| (s.number(5 + i as c_int) as u32).saturating_sub(1));
    let now = (uri.clone(), [first, last, a, b, c, d]);
    let (old, seen) = std::mem::replace(&mut STATE.lock().unwrap().front, now);
    let changed = old != uri;
    let there = !uri.is_empty();
    let uri = if there { uri } else { old } + "\0";
    if changed {
        let mut out = Out::new(46);
        out.text(0x10, &uri);
        out.0[6] = usize::from(there);
        unsafe { tell(service, &out) };
    }
    if there && (changed || seen[2..] != [a, b, c, d]) {
        let mut out = Out::new(40);
        out.text(0x10, &uri);
        out.position(0x30, a, b);
        out.position(0x38, c, d);
        unsafe { tell(service, &out) };
    }
    if there && (changed || seen[..2] != [first, last]) {
        let mut out = Out::new(41);
        // The first line and how many.
        out.position(0x10, first, last + 1 - first);
        out.text(0x18, &uri);
        unsafe { tell(service, &out) };
    }
    0
}

/// `ask(service, request, uri, what, line, column, trigger)`: a completion, hover, parameter hint or
/// declaration at a 1-based position of the last text. Returns whether the server has the script.
pub unsafe extern "C-unwind" fn ask(l: L) -> c_int {
    let s = S(l);
    let service = unsafe { *((api().topointer)(l, 1) as *const usize) };
    let what = s.text(4).unwrap_or_default();
    let kind = match what.as_str() {
        "Complete" => 15,
        "Hover" => 11,
        "Declaration" => 17,
        _ => 12,
    };
    let request = s.number(2) as u64;
    let key = unsafe { server(service) }.map(|server| (server, s.text(3).unwrap_or_default()));
    let asked = key.and_then(|key| {
        let mut state = STATE.lock().unwrap();
        let native = crate::headless::no_shell();
        (native || state.docs.contains_key(&key)).then(|| {
            // The shell waits for its latest question of each kind only.
            state.asked.retain(|_, &mut (old, asked)| {
                if asked == kind {
                    SERVING.lock().unwrap().remove(&old);
                }
                asked != kind
            });
            // A completion is kept by its number, so there are not more of them.
            state.next = state.next % 256 + 1;
            // Studio can ask for its own completions on the same connection.
            let next = state.next + if native { 0x4000_0000 } else { 0 };
            state.asked.insert(next, (request, kind));
            (key.1, next)
        })
    });
    let known = asked.is_some();
    if let Some((uri, id)) = asked {
        let uri = uri + "\0";
        let trigger = s.text(7).unwrap_or_default() + "\0";
        let mut out = Out::new(kind);
        out.0[2] = id as usize;
        out.text(0x18, &uri);
        out.position(0x38, s.number(5) as u32 - 1, s.number(6) as u32 - 1);
        if kind == 15 {
            out.0[8] = 1;
            if trigger.len() > 1 {
                out.0[8] = 2;
                out.text(0x48, &trigger);
                out.0[13] = 1;
            }
        }
        if kind == 12 {
            // As Studio's box asks: the text changed while this form of the function is shown.
            let form = s.text(7).and_then(|t| t.parse().ok()).unwrap_or(0usize);
            (out.0[8], out.0[14], out.0[18]) = (3, 1, form | 1 << 32);
            (out.0[20], out.0[21]) = (1, 1);
        }
        if kind == 15 {
            unsafe { complete(service, out, [uri, trigger]) };
        } else {
            unsafe { tell(service, &out) };
        }
    }
    unsafe { (api().pushboolean)(l, known.into()) };
    1
}

/// `issues(service, request)`: the scripts in which the server found something, by line, then those
/// where that changed since. The window's request is asked again when it does, until this is called
/// without arguments; `issues(uri)` says that a script has another path. `issues(request, scripts)`
/// sends what was found, with the id of each and its path, or none if it is gone.
pub unsafe extern "C-unwind" fn issues(l: L) -> c_int {
    let kind = S(l).kind(1);
    let server = (kind == T_USERDATA)
        .then(|| unsafe { server(*((api().topointer)(l, 1) as *const usize)) })
        .flatten();
    let mut state = STATE.lock().unwrap();
    if kind == T_USERDATA {
        let window = Some(S(l).number(2) as u64);
        let mut news = std::mem::take(&mut state.news);
        let before = std::mem::replace(&mut state.shown, window);
        if before != window {
            news = state.issues.keys().cloned().collect();
        }
        S(l).str(&Vec::from_iter(news).join("\n"));
        drop(state);
        if let (None, Some(server)) = (before, server) {
            unsafe { analyze_all(server) };
        }
        return 1;
    }
    if kind != T_NUMBER {
        match S(l).text(1) {
            Some(uri) => state.changed(&uri),
            None => state.shown = None,
        }
        return 0;
    }
    let scripts: Vec<(String, u64, String)> =
        serde_json::from_str(&S(l).text(2).unwrap_or_default()).unwrap_or_default();
    let mut rows = Vec::new();
    for (uri, id, path) in scripts {
        let row = |line, cells| ScriptRow { id, line, cells };
        let found =
            (state.issues.get(&uri)).filter(|_| !path.is_empty() && state.rules[0] & 1 != 0);
        rows.push(row(0, vec![path]));
        rows.extend(
            (found.into_iter().flatten())
                .map(|(line, severity, text)| row(*line, vec![severity.to_string(), text.clone()])),
        );
    }
    drop(state);
    crate::service::send(
        S(l).number(1) as u64,
        &crate::service::Out::ScriptRows(rows),
    );
    0
}

static DESCRIBED: AtomicUsize = AtomicUsize::new(0);

/// Writes to `out`, its text first, what `docs` say of `symbol`. Renium leaves them out of the
/// engine: the shell, which has them, gets the symbol.
unsafe extern "C-unwind" fn described(
    out: usize,
    docs: usize,
    symbol: usize,
    options: usize,
) -> usize {
    // SAFETY: a call of the engine, which takes the symbol with it.
    unsafe {
        let name = crate::signin::string_at(symbol as *const u8);
        let original: unsafe extern "C-unwind" fn(usize, usize, usize, usize) -> usize =
            std::mem::transmute(DESCRIBED.load(Acquire));
        original(out, docs, symbol, options);
        if docs == 0 {
            let text = &mut *(out as *mut Text);
            if text[3] > 15 {
                members::free(text[0], text[3] + 1);
            }
            *text = given(name.as_bytes());
        }
    }
    out
}

static HINTED: AtomicUsize = AtomicUsize::new(0);

/// The same for a parameter hint. Without a symbol the function is a script's own, and the text the
/// comment above it.
unsafe extern "C-unwind" fn hinted(
    out: usize,
    docs: *const usize,
    symbol: usize,
    source: usize,
    more: usize,
) -> usize {
    // SAFETY: a call of the engine, which takes the symbol with it.
    unsafe {
        let there = |optional: usize, at: usize| *((optional + at) as *const u8) != 0;
        let name = (there(symbol, 0x20)).then(|| crate::signin::string_at(symbol as *const u8));
        let original: unsafe extern "C-unwind" fn(
            usize,
            *const usize,
            usize,
            usize,
            usize,
        ) -> usize = std::mem::transmute(HINTED.load(Acquire));
        original(out, docs, symbol, source, more);
        if let Some(name) = name.filter(|_| *docs == 0 && !there(out, 0x40)) {
            // Markdown, the text, and no texts for the parameters.
            let [a, b, c, d] = given(name.as_bytes());
            *(out as *mut [usize; 9]) = [1, a, b, c, d, 0, 0, 0, 1];
        }
    }
    out
}

/// `done(service, kind, request, fault)`: what a plugin asked for through the service is done, or
/// not, for the reason `fault`.
pub unsafe extern "C-unwind" fn done(l: L) -> c_int {
    let s = S(l);
    let fault = s.text(4).map(|fault| fault + "\0");
    let mut out = Out::new(s.number(2) as usize);
    out.0[2] = s.number(3) as usize;
    out.0[9] = fault.is_none().into();
    if let Some(fault) = &fault {
        out.text(0x50, fault);
        out.0[14] = 1;
    }
    unsafe { tell(*((api().topointer)(l, 1) as *const usize), &out) };
    0
}

/// Our functor's operations: only the call, as it is copied in place and holds nothing to free.
static OPS: [Call; 3] = [reply; 3];

/// What the server or the service sends, a `shared_ptr` the caller releases. What is not ours goes on
/// to Studio, and so does what plugins can change: the service calls them and sends it again.
unsafe extern "C-unwind" fn reply(data: usize, message: *const usize, _: usize) {
    unsafe {
        let of_server = *((data + 8) as *const usize) != 0;
        let plugins = [
            &b".?AUCompletionResponse@LSP@RBX@@"[..],
            b".?AUPublishDiagnosticsNotification@LSP@RBX@@",
        ];
        let name = In(*message).name();
        if !(of_server && plugins.contains(&name)) && answer(name, In(*message)) {
            return;
        }
        let original = *(data as *const *const Functor);
        let ops = (*original)[3];
        if ops & !7 != 0 {
            let held = if ops & 2 != 0 {
                original as usize
            } else {
                (*original)[0]
            };
            (*((ops & !7) as *const Call))(held, message, ops & !7);
        }
    }
}

/// A field of a C++ object the server sent.
#[derive(Clone, Copy)]
struct In(usize);

impl In {
    /// The class of a message.
    fn name(self) -> &'static [u8] {
        let &(base, _) = RULE.get().unwrap();
        unsafe {
            let locator = *((self.word() - 8) as *const usize);
            let descriptor = *((locator + 12) as *const u32) as usize;
            CStr::from_ptr((base + descriptor + 16) as *const c_char).to_bytes()
        }
    }
    fn at(self, offset: usize) -> Self {
        Self(self.0 + offset)
    }
    fn word(self) -> usize {
        // SAFETY: a field of a message whose class its RTTI named.
        unsafe { *(self.0 as *const usize) }
    }
    fn int(self) -> u32 {
        // SAFETY: as above.
        unsafe { *(self.0 as *const u32) }
    }
    fn flag(self) -> bool {
        // SAFETY: as above.
        unsafe { *(self.0 as *const u8) != 0 }
    }
    fn text(self) -> String {
        let len = self.at(16).word();
        let from = if self.at(24).word() >= 16 {
            self.word()
        } else {
            self.0
        };
        // SAFETY: an MSVC `std::string`.
        let raw = unsafe { std::slice::from_raw_parts(from as *const u8, len) };
        String::from_utf8_lossy(raw).into_owned()
    }
    /// An optional whose flag is `flag` bytes in.
    fn some(self, flag: usize) -> Option<Self> {
        self.at(flag).flag().then_some(self)
    }
    /// An optional string.
    fn note(self) -> String {
        self.some(0x20).map(Self::text).unwrap_or_default()
    }
    /// Optional documentation: how it is marked up, then the text.
    fn markup(self) -> String {
        self.some(0x28).map(|m| m.at(8).text()).unwrap_or_default()
    }
    /// The elements of a vector.
    fn list(self, size: usize) -> impl ExactSizeIterator<Item = Self> {
        (self.word()..self.at(8).word()).step_by(size).map(Self)
    }
    fn range(self) -> [u32; 4] {
        [0, 4, 8, 12].map(|at| self.at(at).int())
    }
    fn edit(self) -> Option<Self> {
        self.at(0x100).some(0x40)
    }
}

/// Luau's name for the type of something it cannot tell yet, such as a name half typed.
const UNKNOWN: &str = "*error-type*";
const ANY: &str = "any";

/// The text of a call with the places of its parameters in it.
fn known(mut label: String, parameters: &mut [ScriptParameter]) -> String {
    while let Some(at) = label.find(UNKNOWN) {
        label.replace_range(at..at + UNKNOWN.len(), ANY);
        for place in parameters.iter_mut().flat_map(|p| &mut p.label) {
            if *place as usize > at {
                *place -= (UNKNOWN.len() - ANY.len()) as u32;
            }
        }
    }
    label
}

fn completion(item: In) -> CompletionItem {
    let label = item.text();
    let edit = item.edit();
    let tagged = |tag: u32| {
        (item.at(0x28).some(0x18)).is_some_and(|tags| tags.list(4).any(|t| t.int() == tag))
    };
    CompletionItem {
        insert_text: edit.map_or_else(|| label.clone(), In::text),
        from: edit.map(|e| e.at(0x24).int()),
        label,
        // LSP's CompletionItemKind.
        kind: match item.at(0x20).int() {
            2 => Kind::Method,
            3 | 4 => Kind::Function,
            5 | 10 => Kind::Property,
            7 | 8 | 22 => Kind::Class,
            13 | 20 => Kind::Enum,
            14 => Kind::Keyword,
            15 => Kind::Snippet,
            23 => Kind::Event,
            _ => Kind::Variable,
        },
        detail: item.at(0x48).note().replace(UNKNOWN, ANY),
        doc: item.at(0x70).markup(),
        link: item.at(0xa8).note(),
        sample: item.at(0xd0).note(),
        overloads: item.at(0xa0).some(4).map_or(0, In::int),
        wrong: tagged(2),
        deprecated: tagged(1),
    }
}

/// A plugin can replace several lines. Give scripts both ranges in ScriptDocument coordinates.
fn suggestion(item: In) -> serde_json::Value {
    let c = completion(item);
    let edit = item.edit().map(|e| {
        json!({
            "newText": c.insert_text,
            "insert": e.at(0x20).range().map(|n| n + 1),
            "replace": e.at(0x30).range().map(|n| n + 1),
        })
    });
    json!({ "label": c.label, "kind": c.kind, "detail": c.detail, "textEdit": edit })
}

/// What a plugin wants of an open script, or to open one, for the Luau side.
fn wish(name: &[u8], message: In) -> Option<serde_json::Value> {
    let (uri, detail) = match name {
        b".?AURobloxOpenScriptDocumentRequest@LSP@RBX@@"
        | b".?AURobloxCloseScriptDocumentRequest@LSP@RBX@@" => {
            (message.at(0x18).text(), json!(null))
        }
        b".?AURobloxCursorMoveRequest@LSP@RBX@@" => {
            (message.at(0x40).text(), json!(message.at(0x18).range()))
        }
        b".?AUWorkspaceApplyEditRequest@LSP@RBX@@" => {
            let document = message.at(0x40).some(0x18)?.list(0x40).next()?;
            let edits: Vec<_> = (document.at(0x28).list(0x38))
                .map(|e| json!([e.range(), e.at(0x10).text()]))
                .collect();
            (document.text(), json!(edits))
        }
        _ => return None,
    };
    let kind = message.at(8).int();
    // A script's is its GUID and the kind of its DataModel. Studio's editor has the assets, and what
    // it opened by itself.
    let (guid, _) = uri.rsplit_once('_')?;
    let guid = guid.trim_matches(['{', '}']);
    let ours = if kind == 24 {
        guid.len() == 36 && guid.bytes().all(|b| b == b'-' || b.is_ascii_hexdigit())
    } else {
        STATE.lock().unwrap().docs.keys().any(|key| key.1 == uri)
    };
    ours.then(
        || json!({"kind": kind, "request": message.at(0x10).int(), "uri": uri, "detail": detail}),
    )
}

/// Handle our own questions. With no shell, leave Studio in charge of all document events.
fn answer(name: &[u8], message: In) -> bool {
    let native = crate::headless::no_shell();
    if native && name != b".?AUCompletionResponse@LSP@RBX@@" {
        return false;
    }
    if name == b".?AUPublishDiagnosticsNotification@LSP@RBX@@" {
        // A flag of Studio's puts "lsc:" before it.
        let uri = message.at(0x10).text();
        let uri = uri.trim_start_matches("lsc:");
        let items: Vec<_> = (message.at(0x38).list(0xa8))
            .map(|d| {
                (
                    d.at(0).range(),
                    d.at(0x10).int(),
                    d.at(0x68).text(),
                    d.at(0x88).text(),
                )
            })
            .collect();
        let mut state = STATE.lock().unwrap();
        let mut issues: Vec<_> = (items.iter())
            .map(|([line, col, ..], severity, source, text)| {
                let (line, col) = (line + 1, col + 1);
                (line, *severity, format!("{source}: ({line},{col}) {text}"))
            })
            .collect();
        issues.sort_by_key(|issue| issue.0);
        let before = if issues.is_empty() {
            state.issues.remove(uri)
        } else {
            state.issues.insert(uri.to_owned(), issues)
        };
        if before.as_ref() != state.issues.get(uri) {
            state.changed(uri);
        }
        let Some((_, doc)) = state.docs.iter_mut().find(|(key, _)| key.1 == uri) else {
            return false;
        };
        SERVING
            .lock()
            .unwrap()
            .remove(&std::mem::take(&mut doc.request));
        let items: Vec<_> = (items.iter())
            .map(
                |&([line, col, end_line, end_col], severity, _, ref message)| Diagnostic {
                    line: line + 1,
                    col: col + 1,
                    end_line: end_line + 1,
                    end_col: end_col + 1,
                    severity: match severity {
                        1 => DiagnosticSeverity::Error,
                        2 => DiagnosticSeverity::Warning,
                        3 => DiagnosticSeverity::Info,
                        _ => DiagnosticSeverity::Hint,
                    },
                    message,
                },
            )
            .collect();
        let id = doc.id;
        drop(state);
        send(
            0,
            Message::Diagnostics {
                id,
                items: items.as_slice().into(),
            },
        );
        return true;
    }
    if let Some(wish) = wish(name, message) {
        submit(
            0,
            Job::Lua {
                name: "scriptWish",
                args: wish.to_string(),
                raw: Raw(Vec::new()),
            },
        );
        return true;
    }
    // For a name of Roblox's own API the server has a page of the documentation opened instead.
    let page = name == b".?AUShowDocumentRequest@LSP@RBX@@";
    let mut state = STATE.lock().unwrap();
    let number = message.at(0x10).int();
    let number = if page {
        state.asked.iter().find(|(_, a)| a.1 == 17).map(|(n, _)| *n)
    } else {
        Some(number)
    };
    let Some((request, _)) = number.and_then(|n| state.asked.remove(&n)) else {
        return page || name == b".?AUDeclarationResponse@LSP@RBX@@";
    };
    drop(state);
    SERVING.lock().unwrap().remove(&request);
    if page {
        declared(request, 0, [0; 4], &message.at(0x18).text());
        return true;
    }
    if message.at(0x18).some(0x28).is_some() {
        let error = message.at(0x18).text();
        if native {
            fail(request, &error);
            return true;
        }
        line(format_args!("language: {request}: {error}"));
    }
    let out = match name {
        b".?AUCompletionResponse@LSP@RBX@@" => {
            let items = message.at(0x50).list(0x158);
            if native {
                let body = serde_json::to_vec(&items.map(suggestion).collect::<Vec<_>>()).unwrap();
                if body.len() > renium_ipc::MAX_PAYLOAD - 256 {
                    fail(request, "Script completions exceed the size of one reply");
                } else {
                    send(
                        request,
                        Message::CloudResponse {
                            status: 200,
                            body: &body,
                        },
                    );
                }
                return true;
            }
            let mut items: Vec<_> = items.map(completion).collect();
            // One message holds them all; what does not fit loses its documentation.
            let mut room = renium_ipc::MAX_PAYLOAD / 2;
            for item in &mut items {
                let size = item.doc.len() + item.sample.len() + item.detail.len();
                if size > room {
                    (item.doc, item.sample) = Default::default();
                }
                room = room.saturating_sub(size);
            }
            Message::Completions { items, exact: true }
        }
        b".?AUHoverResponse@LSP@RBX@@" => {
            Message::ScriptHover(message.at(0x48).some(0xb0).map(|h| ScriptHover {
                title: h.at(0x18).text().replace(UNKNOWN, ANY),
                detail: h.at(0x38).text(),
                doc: h.at(0x58).markup(),
                link: h.at(0x88).note(),
            }))
        }
        b".?AUSignatureHelpResponse@LSP@RBX@@" => {
            Message::ScriptSignatures(message.at(0x48).some(0x28).map(|h| {
                let chosen = |at: In| at.some(4).map(In::int);
                ScriptSignatures {
                    active: chosen(h.at(0x18)).unwrap_or(0),
                    signatures: (h.list(0x70))
                        .map(|s| {
                            let mut parameters: Vec<_> = (s.at(0x50).list(0x60))
                                .map(|p| ScriptParameter {
                                    label: [p.int(), p.at(4).int()],
                                    doc: p.at(8).markup(),
                                })
                                .collect();
                            ScriptSignature {
                                label: known(s.text(), &mut parameters),
                                doc: s.at(0x20).markup(),
                                parameter: (chosen(s.at(0x68)).or(chosen(h.at(0x20)))).unwrap_or(0),
                                parameters,
                            }
                        })
                        .collect(),
                }
            }))
        }
        b".?AUDeclarationResponse@LSP@RBX@@" => {
            let place = message.at(0x48).some(0x30);
            let uri = place.map(In::text).unwrap_or_default();
            let range = place.map_or([0; 4], |p| p.at(0x20).range());
            let open = |state: &State| Some(state.docs.iter().find(|(key, _)| key.1 == uri)?.1.id);
            let id = open(&STATE.lock().unwrap());
            if uri.starts_with("https:") {
                declared(request, 0, range, &uri);
            } else if let Some(id) = id.or(uri.is_empty().then_some(0)) {
                declared(request, id, range, "");
            } else {
                let args = json!({ "uri": uri, "line": range[0] + 1, "col": range[1] + 1 });
                submit(
                    request,
                    Job::Lua {
                        name: "declared",
                        args: args.to_string(),
                        raw: Raw(Vec::new()),
                    },
                );
            }
            return true;
        }
        _ => return true,
    };
    send(request, out);
    true
}

fn declared(request: u64, id: u64, [line, col, ..]: [u32; 4], link: &str) {
    send(
        request,
        Message::ScriptDeclaration {
            id,
            line: line + 1,
            col: col + 1,
            link,
        },
    );
}

#[test]
fn a_change_is_only_what_differs() {
    let at = |line: usize, col: usize| line | col << 32;
    let mut new = "local a = 1\nprint(a)\n".to_owned();
    for (text, range, put) in [
        ("local a = 12\nprint(a)\n", [at(0, 11), at(0, 11)], "2"),
        ("local a = 12\n\nprint(a)\n", [at(1, 0), at(1, 0)], "\n"),
        ("local a = 12\nprint(a)\n", [at(1, 0), at(2, 0)], ""),
        (
            "local \u{e9} = 12\nprint(a)\n",
            [at(0, 6), at(0, 7)],
            "\u{e9}",
        ),
        (
            "local \u{e8} = 12\nprint(a)\n",
            [at(0, 6), at(0, 8)],
            "\u{e8}",
        ),
        ("", [at(0, 0), at(2, 0)], ""),
    ] {
        assert_eq!(changed(&new, text), (range, put), "{text}");
        new = text.to_owned();
    }
}

#[test]
fn a_type_not_known_yet_is_any() {
    let part = |from, to| ScriptParameter {
        label: [from, to],
        doc: String::new(),
    };
    let mut parts = [part(6, 12), part(14, 26), part(28, 37)];
    let label = known(
        "print(string, *error-type*, ...: T...): ()".into(),
        &mut parts,
    );
    let shown = parts.map(|p| label[p.label[0] as usize..p.label[1] as usize].to_owned());
    assert_eq!(shown, ["string", "any", "...: T..."]);
}

#[test]
fn a_server_with_the_analysis_hears_its_own_kind() {
    extern "C" fn edited(place: u32) -> u32 {
        place
    }
    // SAFETY: `kind` takes the argument of the call it stands for along.
    let ask: extern "C" fn(u32) -> u32 = unsafe { std::mem::transmute(kind as *const ()) };
    KIND.store(edited as *const () as usize, Relaxed);
    assert_eq!(ask(0), 3);
    WITH.fetch_add(1, SeqCst);
    assert_eq!(ask(0), 0);
    WITH.fetch_sub(1, SeqCst);
    assert_eq!(ask(0), 3);
}
