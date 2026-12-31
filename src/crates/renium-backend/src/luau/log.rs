//! What scripts, plugins and the engine print, as Studio's Output shows it.
use super::*;
use crate::task::Local;
use std::collections::BTreeMap;
use std::sync::atomic::AtomicU32;
use std::time::{Duration, Instant};

/// See `Log` in renium-prep.
#[derive(Clone, Copy, Deserialize)]
pub struct Rule {
    heard: [(usize, usize); 2],
    service: usize,
    from: usize,
    own: usize,
    text: usize,
    value: (usize, usize),
    table: (usize, usize),
}

type Marks = [Vec<[u32; 3]>; 2];

struct Line {
    /// The number of the DataModel whose `LogService` heard it.
    from: u32,
    kind: u32,
    text: String,
    at: u64,
    engine: bool,
    /// Names and tables, see `Message::LogMessage`.
    marks: Marks,
    source: Option<(String, u32)>,
}

impl Line {
    fn send(&self, role: Option<renium_ipc::PlayRole>) {
        output(
            self.kind,
            &self.text,
            self.at,
            role,
            Some(self.engine),
            self.marks.each_ref().map(|m| &**m),
            self.source.as_ref().map(|(guid, line)| (&**guid, *line)),
        );
    }
}

#[derive(Default)]
struct Log {
    /// The DataModels the shell shows, by number.
    followed: Vec<(u32, Option<renium_ipc::PlayRole>)>,
    /// The one of the place, or this process's own of a test. What comes from none goes with it.
    place: u32,
    /// Printed in DataModels the shell does not show, or not yet.
    early: Vec<Line>,
    /// The scripts of the last lines, each with its DataModel: it tells their names in its next step.
    asked: Vec<(u32, String)>,
    /// Which names the shell has.
    told: BTreeMap<String, [String; 2]>,
}

impl Log {
    /// Send what a DataModel printed so far, and from now on each line at once.
    fn show(&mut self, id: u32, role: Option<renium_ipc::PlayRole>) {
        if self.followed.iter().all(|f| f.0 != id) {
            self.followed.push((id, role));
            for line in self.early.extract_if(.., |line| line.from == id) {
                line.send(role);
            }
        }
    }
}

/// How many scripts a Stop has ended before Studio would have, whose errors have yet to come, and how much
/// of the last one's lines came: nothing, the error or the beginning of its stack. Then until when they
/// can come: a script that catches its error may print nothing.
static CUT: Mutex<(u32, u8, Option<Instant>)> = Mutex::new((0, 0, None));

/// Such a script had no more time than others that a Stop ends while they wait. It may be a good one, so
/// nobody hears that it never yields. Without `more` a test begins, and those before it are forgotten.
pub(super) fn cut(more: bool) {
    let mut cut = CUT.lock().unwrap();
    *cut = if more {
        let before = if comes(cut.2) { cut.0 } else { 0 };
        (
            before + 1,
            cut.1,
            Some(Instant::now() + Duration::from_secs(5)),
        )
    } else {
        (0, 0, None)
    };
}

fn comes(until: Option<Instant>) -> bool {
    until.is_some_and(|until| Instant::now() < until)
}

fn is_cut(text: &str) -> bool {
    let mut cut = CUT.lock().unwrap();
    let (hidden, next) = match cut.1 {
        1 if text == "Stack Begin" => (true, 2),
        2 => (true, if text == "Stack End" { 0 } else { 2 }),
        _ if cut.0 > 0
            && comes(cut.2)
            && text.ends_with("Script timeout: exhausted allowed execution time") =>
        {
            cut.0 -= 1;
            (true, 1)
        }
        _ => (false, 0),
    };
    cut.1 = next;
    hidden
}

#[cfg(test)]
#[test]
fn what_a_stop_cuts_is_not_told() {
    let lines = [
        "Main:3: Script timeout: exhausted allowed execution time",
        "Stack Begin",
        "Script 'Workspace.Main', Line 3",
        "Stack End",
        "saved",
        "Main:3: Script timeout: exhausted allowed execution time",
        "Stack Begin",
        "Stack End",
    ];
    cut(true);
    assert_eq!(
        lines.map(is_cut),
        [true, true, true, true, false, false, false, false]
    );
    cut(true);
    // An error that a script caught and printed has no stack.
    assert_eq!(
        [lines[0], lines[4], lines[1]].map(is_cut),
        [true, false, false]
    );
    cut(true);
    cut(false);
    assert!(!is_cut(lines[0]));
    // A script caught that error in silence. Another one's comes later.
    cut(true);
    CUT.lock().unwrap().2 = Some(Instant::now());
    assert!(!is_cut(lines[0]));
}

const STACK: &str = "\nStack Begin";

/// Where a command was when an error ended its thread, in the engine's words.
pub(super) fn stack(s: S, thread: c_int) -> String {
    let mut lines = STACK.to_owned();
    for level in 0.. {
        let top = s.top();
        s.call_global(c"debug", c"info", 3, |s| {
            s.dup(thread);
            s.int(level);
            s.str("sln");
            3
        });
        let (source, line, name) = (s.text(-3), s.number(-2), s.text(-1));
        s.truncate(top);
        let Some(source) = source else { break };
        if source != "[C]" {
            lines += &format!("\nScript '{source}', Line {line}");
            if let Some(name) = name.filter(|name| !name.is_empty()) {
                lines += &format!(" - function {name}");
            }
        }
    }
    lines + "\nStack End"
}

/// The answer to a request that failed. A command's error has its `stack`.
pub fn failed(request: u64, error: &str) {
    let (error, stack) = error.split_at(error.find(STACK).unwrap_or(error.len()));
    fail(request, error);
    for line in stack.lines().skip(1) {
        output(1, line, now(), None, Some(true), [&[]; 2], None);
    }
}

/// Something about Studio itself, for its Output.
pub fn warn(text: &str) {
    output(2, text, now(), None, Some(true), [&[]; 2], None);
}

static RULE: OnceLock<(usize, Rule)> = OnceLock::new();
static HEARD: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static VALUE: AtomicUsize = AtomicUsize::new(0);
static TABLE: AtomicUsize = AtomicUsize::new(0);
static LOG: Mutex<Log> = Mutex::new(Log {
    followed: Vec::new(),
    place: 0,
    early: Vec::new(),
    asked: Vec::new(),
    told: BTreeMap::new(),
});
/// Whether scripts are `asked` for.
static ASKED: AtomicBool = AtomicBool::new(false);

/// The text for Output that is being written.
#[derive(Default)]
struct Text {
    /// How many tables the value is in.
    tables: u32,
    /// On a second pass distinguish our markers from identical bytes in script text.
    probe: bool,
    /// What stands for the numbers between `MARKS`, and the number of an instance.
    marked: Vec<(String, Option<u32>)>,
    /// The addresses of the tables that `TABLE_MARK` stands for, in the order of the text.
    addresses: Vec<Option<u64>>,
}

static TEXT: Local<Text> = Local::new();
/// What is printed here is Renium's.
static OWN: Local<()> = Local::new();

/// `echo(text)`: `print` without a script, which would be the one whose rights this has.
pub(super) unsafe extern "C-unwind" fn echo(l: L) -> c_int {
    let s = S(l);
    s.global(c"print");
    s.dup(1);
    OWN.with((), || unsafe { (api().call)(l, 1, 0) });
    0
}

/// The instances printed last, held weakly.
struct Printed {
    /// The number of the first.
    first: u32,
    held: VecDeque<[usize; 2]>,
}

static PRINTED: Mutex<Printed> = Mutex::new(Printed {
    first: 0,
    held: VecDeque::new(),
});

impl Printed {
    /// Its number.
    ///
    /// # Safety
    /// `shared` is a live `shared_ptr<Instance>`.
    unsafe fn hold(&mut self, shared: [usize; 2]) -> u32 {
        const MOST: usize = 20_000;
        // SAFETY: MSVC counts the weak references at 12 of the control block.
        unsafe {
            (*((shared[1] + 12) as *const AtomicU32)).fetch_add(1, Relaxed);
            if self.held.len() == MOST
                && let Some([_, control]) = self.held.pop_front()
            {
                crate::release_weak(control);
                self.first += 1;
            }
        }
        self.held.push_back(shared);
        self.first + self.held.len() as u32 - 1
    }

    fn alive(&self, number: u32) -> Option<usize> {
        let &[instance, control] = self.held.get(number.checked_sub(self.first)? as usize)?;
        // SAFETY: the weak reference keeps the control block, whose strong count is at 8.
        (unsafe { *((control + 8) as *const u32) } != 0).then_some(instance)
    }
}

/// Select a printed instance, if it is in this DataModel.
pub(super) fn select(s: S, number: u32) {
    let Some(instance) = PRINTED.lock().unwrap().alive(number) else {
        return;
    };
    // SAFETY: an Instance userdata holds its shared_ptr.
    let same = |at| unsafe { *((api().topointer)(s.0, at) as *const usize) } == instance;
    let game = s.global(c"game");
    let all = s.method(game, c"GetDescendants", 1, |_| 0);
    s.dup(game);
    for i in 1..=unsafe { (api().objlen)(s.0, all) } {
        if same(-1) {
            break;
        }
        s.pop(1);
        unsafe { (api().rawgeti)(s.0, all, i) };
    }
    if same(-1) {
        let found = s.top();
        s.method(s.service(c"Selection"), c"Set", 0, |s| {
            unsafe { (api().createtable)(s.0, 1, 0) };
            let list = s.top();
            s.int(1);
            s.dup(found);
            unsafe { (api().rawset)(s.0, list) };
            1
        });
    }
}

pub(super) fn install(base: usize, rule: Option<Rule>) {
    let Some(rule) = rule else { return };
    let _ = RULE.set((base, rule));
    let hooks = [
        heard::<0> as *const () as usize,
        heard::<1> as *const () as usize,
    ];
    // SAFETY: prep checked the first instructions of each; the engine has not started.
    unsafe {
        for (((at, n), hook), original) in rule.heard.into_iter().zip(hooks).zip(&HEARD) {
            crate::frame::detour(base + at, n, hook, original);
        }
        let (at, n) = rule.value;
        crate::frame::detour(base + at, n, value as *const () as usize, &VALUE);
        let (at, n) = rule.table;
        crate::frame::detour(base + at, n, table as *const () as usize, &TABLE);
    }
}

/// The native listener hears a print immediately. MessageOut comes a step later.
pub(super) fn immediate() -> bool {
    RULE.get().is_some()
}

/// Send what this DataModel printed so far, then all it prints. A test has its role already.
pub(super) fn follow(t: L) {
    let s = S(t);
    let service = s.service(c"LogService");
    let Some((_, rule)) = RULE.get() else {
        return connect(s, service, c"MessageOut", message_out);
    };
    // SAFETY: an Instance userdata holds its shared_ptr.
    let id = unsafe { number(*((api().topointer)(t, service) as *const usize), rule) };
    let role = play_role(t);
    let mut log = LOG.lock().unwrap();
    if edit_vm(t) {
        log.place = id;
    }
    log.followed.retain(|f| f.0 != id);
    log.show(id, role);
}

/// A step has to tell the names of scripts.
pub(super) fn asked() -> bool {
    ASKED.load(Acquire)
}

/// Tell the names of the scripts whose lines came from this DataModel.
pub(super) fn tell(t: L) {
    let s = S(t);
    let (_, rule) = RULE.get().unwrap();
    let service = s.service(c"LogService");
    // SAFETY: an Instance userdata holds its shared_ptr.
    let id = unsafe { number(*((api().topointer)(t, service) as *const usize), rule) };
    let mut log = LOG.lock().unwrap();
    let mine: Vec<_> = log.asked.extract_if(.., |a| a.0 == id).collect();
    ASKED.store(!log.asked.is_empty(), Release);
    drop(log);
    let scripts = s.service(c"ScriptRegistrationService");
    for (_, guid) in mine {
        s.truncate(scripts);
        let script = s.method(scripts, c"GetSourceContainerByScriptGuid", 1, |s| {
            s.str(&format!("{{{guid}}}"));
            1
        });
        if s.kind(script) == T_NIL {
            continue;
        }
        let name = s.text(s.field(script, c"Name")).unwrap_or_default();
        let path = s.text(s.method(script, c"GetFullName", 1, |_| 0));
        let names = [name, path.unwrap_or_default()];
        let told = &mut LOG.lock().unwrap().told;
        if told.get(&guid) != Some(&names) {
            let [name, path] = &names;
            let guid = &guid;
            send(0, renium_ipc::Message::LogScript { guid, name, path });
            told.insert(guid.clone(), names);
        }
    }
}

/// A test ended, or its last copy is gone, and what its DataModels did not tell any more.
pub(crate) fn ended() {
    let mut log = LOG.lock().unwrap();
    let place = log.place;
    // A script can still print after Stop, until Studio destroys the copies of the place.
    if !crate::frame::test_there() {
        log.followed.retain(|a| a.0 == place);
    }
    log.asked.retain(|a| a.0 == place);
    ASKED.store(!log.asked.is_empty(), Release);
}

/// The script and the line in the link of a message,
/// `rbxopenscript://www.example.com/dummy?scriptGuid=%7B12143878-...%7D&gst=2#5`.
fn source(link: &str) -> Option<(String, u32)> {
    let (_, guid) = link.split_once("scriptGuid=%7B")?;
    let (guid, _) = guid.split_once("%7D")?;
    let line = link.rsplit(|c: char| !c.is_ascii_digit()).next()?;
    Some((guid.to_owned(), line.parse().ok()?))
}

unsafe fn number(service: usize, rule: &Rule) -> u32 {
    unsafe { *((service + rule.own) as *const u32) }
}

/// `LogService`'s listener for lines, or with `VALUES` for values. `message` begins with its kind,
/// whose it is and the line, a `std::string`.
unsafe extern "C-unwind" fn heard<const VALUES: usize>(listener: usize, message: usize) {
    /// Not for the scripts either.
    const HIDDEN: u32 = 4;
    const CLIENT: u32 = 1;
    const SERVER: u32 = 2;
    /// Not a script's of the place, a test or a plugin.
    const ENGINE: u32 = 4;
    /// Where the link to its script is, a `std::string` too.
    const LINK: usize = 0x48;
    let (base, rule) = RULE.get().unwrap();
    // SAFETY: a call of the engine, whose service it holds; the fields prep read in the original.
    unsafe {
        let original: unsafe extern "C-unwind" fn(usize, usize) =
            std::mem::transmute(HEARD[VALUES].load(Acquire));
        let [kind, whose] = *(message as *const [u32; 2]);
        let own = number(*((listener + rule.service) as *const usize), rule);
        let from = *((message + rule.from) as *const u32);
        let place = LOG.lock().unwrap().place;
        if (from == own || from == 0 && (place == 0 || place == own)) && kind != HIDDEN {
            let (text, marks) = if VALUES == 1 {
                written(base + rule.text, message)
            } else {
                let text = crate::signin::string_at((message + 8) as *const u8);
                (text, Marks::default())
            };
            // Only the window links a line to the script and to the instances it printed.
            let source = if crate::headless::no_shell() || OWN.there() {
                None
            } else {
                source(&crate::signin::string_at((message + LINK) as *const u8))
            };
            if crate::headless::on() && is_cut(&text) {
                return original(listener, message);
            }
            let line = Line {
                from: own,
                kind,
                text,
                at: now(),
                engine: whose == ENGINE,
                marks,
                source,
            };
            let mut log = LOG.lock().unwrap();
            let mut asks = false;
            if let Some((guid, _)) = &line.source
                && log.asked.iter().all(|a| (a.0, &a.1) != (own, guid))
            {
                log.asked.push((own, guid.clone()));
                ASKED.store(true, Release);
                asks = true;
            }
            // A test's says so itself: a script can stop before the first step shows its DataModel.
            // From then on the engine's lines go at once too, such as those of an error's stack.
            match whose {
                SERVER => log.show(own, Some(renium_ipc::PlayRole::Server)),
                CLIENT => log.show(own, Some(renium_ipc::PlayRole::Client)),
                _ => {}
            }
            match log.followed.iter().find(|f| f.0 == own) {
                Some(&(_, role)) => line.send(role),
                None => log.early.push(line),
            }
            drop(log);
            if asks {
                crate::frame::wake();
            }
        }
        original(listener, message);
    }
}

/// What the engine writes for the values of `message`, and where its instances and tables are.
unsafe fn written(write: usize, message: usize) -> (String, Marks) {
    // SAFETY: the engine's own call, which makes a `std::string` at `text`.
    let render = |probe| unsafe {
        let mut text = [0usize; 4];
        let write: unsafe extern "C-unwind" fn(*mut usize, usize) = std::mem::transmute(write);
        let marks = Text {
            probe,
            ..Text::default()
        };
        let ((), marked) = TEXT.with(marks, || write(text.as_mut_ptr(), message));
        let shown = crate::signin::string_at(text.as_ptr().cast());
        if text[3] > 15 {
            members::free(text[0], text[3] + 1);
        }
        (shown, marked)
    };
    let (shown, marked) = render(false);
    let count = marked.marked.len() + marked.addresses.iter().flatten().count();
    if count == 0 {
        return (shown, Marks::default());
    }
    // A literal marker stays in the same position when we change ours.
    let probe = (shown.matches([MARKS[0], TABLE_MARK]).count() > count).then(|| render(true).0);
    unmark(&shown, &marked, probe.as_deref())
}

/// Between these `value` writes the number of a text.
const MARKS: [char; 2] = ['\u{1}', '\u{2}'];
/// Instead of the brace that a table begins with.
const TABLE_MARK: char = '\u{1d}';

fn unmark(
    text: &str,
    Text {
        marked, addresses, ..
    }: &Text,
    probe: Option<&str>,
) -> (String, Marks) {
    let (mut out, [mut names, mut tables]) = (String::new(), Marks::default());
    let mut addresses = addresses.iter().flatten();
    let mut rest = text;
    while let Some(at) = rest.find([MARKS[0], TABLE_MARK]) {
        let (before, after) = (&rest[..at], &rest[at + 1..]);
        out.push_str(before);
        let offset = text.len() - rest.len() + at;
        if probe.is_some_and(|p| p.as_bytes().get(offset) == Some(&rest.as_bytes()[at])) {
            out.push(rest.as_bytes()[at] as char);
            rest = after;
            continue;
        }
        if rest[at..].starts_with(TABLE_MARK) {
            let address = addresses.next();
            tables.extend(address.map(|&a| [out.len() as u32, (a >> 32) as u32, a as u32]));
            out.push('{');
            rest = after;
            continue;
        }
        let place = after.split_once(MARKS[1]).and_then(|(number, after)| {
            let number: usize = number.parse().ok()?;
            Some((marked.get(number)?, after))
        });
        if let Some(((shown, instance), after)) = place {
            names.extend(instance.map(|number| [out.len() as u32, shown.len() as u32, number]));
            out.push_str(shown);
            rest = after;
        } else {
            out.push(MARKS[0]);
            rest = after;
        }
    }
    out.push_str(rest);
    (out, [names, tables])
}

/// Whether this is `DebugTable`, the type of a printed table, which begins with its address.
unsafe fn debug_table(kind: usize) -> bool {
    static SEEN: AtomicUsize = AtomicUsize::new(0);
    // SAFETY: a type of the engine, whose second field is its name, a `std::string`.
    match SEEN.load(Relaxed) {
        0 => unsafe {
            let name = *((kind + 8) as *const usize) as *const u8;
            let found = crate::signin::string_at(name) == "DebugTable";
            if found {
                SEEN.store(kind, Relaxed);
            }
            found
        },
        seen => seen == kind,
    }
}

/// Writes one value, and what it holds down to `depth`, to a `std::string` at `out`. In Studio's
/// Output an instance is only its name, where `LogService` tells the scripts all its properties,
/// and a string in a table has quotes.
unsafe extern "C-unwind" fn value(
    out: usize,
    variant: usize,
    options: usize,
    depth: c_int,
) -> usize {
    /// Of `Reflection::Type`, at `TYPE` of the type a variant begins with.
    const STRING: u32 = 6;
    const INSTANCE: u32 = 8;
    const TYPE: usize = 0x30;
    /// What a variant holds.
    const HELD: usize = 0x10;
    let (tables, probe) = TEXT
        .get(|t| (Some(t.tables), t.probe))
        .unwrap_or((None, false));
    let links = tables.is_some() && !crate::headless::no_shell();
    // SAFETY: a call of the engine with a live variant.
    unsafe {
        let of = *(variant as *const usize);
        let kind = *((of + TYPE) as *const u32);
        let (instance, quoted) = match tables {
            Some(tables) => (kind == INSTANCE, kind == STRING && tables > 0),
            None => (false, false),
        };
        let depth = match tables {
            _ if instance => 0,
            Some(0) => 100,
            _ => depth,
        };
        // Before those of the tables in it.
        let table = (links && !probe && debug_table(of)).then(|| {
            let address = *((variant + HELD) as *const u64);
            let at = TEXT.get(|t| {
                t.addresses.push(Some(address));
                t.addresses.len() - 1
            });
            at.unwrap()
        });
        let original: unsafe extern "C-unwind" fn(usize, usize, usize, c_int) -> usize =
            std::mem::transmute(VALUE.load(Acquire));
        let shown = original(out, variant, options, depth);
        let bytes = || {
            let long = (*(out as *const [usize; 4]))[3] > 15;
            (if long { *(out as *const usize) } else { out }) as *mut u8
        };
        if let Some(at) = table {
            if *bytes() == b'{' {
                *bytes() = TABLE_MARK as u8;
            } else {
                TEXT.get(|t| t.addresses[at] = None);
            }
        }
        if instance && links || quoted {
            let mut text = crate::signin::string_at(out as *const u8);
            if quoted {
                text = format!("\"{text}\"");
            }
            let number = (instance && !probe).then(|| {
                let held = *((variant + HELD) as *const [usize; 2]);
                PRINTED.lock().unwrap().hold(held)
            });
            let at = TEXT.get(|t| {
                t.marked.push((text, number));
                t.marked.len() - 1
            });
            let at = at.unwrap();
            // A std::string has room for 15 bytes at least.
            let start = if probe { '!' } else { MARKS[0] };
            let mark = format!("{start}{at}{}\0", MARKS[1]);
            (*(out as *mut [usize; 4]))[2] = mark.len() - 1;
            std::ptr::copy_nonoverlapping(mark.as_ptr(), bytes(), mark.len());
        }
        shown
    }
}

/// Writes what a table holds. `how` begins with whether its size stands before it (0) and whether
/// only the values are written (1), as for a list, which has its keys in Studio's Output.
unsafe extern "C-unwind" fn table(
    out: usize,
    variant: usize,
    how: *const [usize; 17],
    options: usize,
    depth: c_int,
) -> usize {
    let shows = |by: i32| TEXT.get(|t| t.tables = t.tables.wrapping_add_signed(by));
    // SAFETY: the engine's own call, with its two flags and four strings, only read, at `how`.
    unsafe {
        let mut how = *how;
        if shows(1).is_some() {
            how[0] &= u32::MAX as usize;
        }
        let original: unsafe extern "C-unwind" fn(
            usize,
            usize,
            *const [usize; 17],
            usize,
            c_int,
        ) -> usize = std::mem::transmute(TABLE.load(Acquire));
        let out = original(out, variant, &how, options, depth);
        shows(-1);
        out
    }
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// `LogService.MessageOut(message, messageType)`, where prep did not find the listener: a step
/// late, and only when the scripts are not stopped.
unsafe extern "C-unwind" fn message_out(l: L) -> c_int {
    let s = S(l);
    let kind = s.number(s.field(2, c"Value")) as u32;
    output(
        kind,
        &String::from_utf8_lossy(bytes(s, 1)),
        now(),
        play_role(l),
        None,
        [&[]; 2],
        None,
    );
    0
}

#[test]
fn marks_give_way_to_their_texts() {
    let marked = [
        ("Workspace".to_owned(), Some(7)),
        ("\"a\u{1}b\"".to_owned(), None),
        ("Main".to_owned(), Some(9)),
    ];
    let marked = Text {
        marked: marked.into(),
        addresses: vec![Some(0x1_0000_0002), None, Some(3)],
        ..Default::default()
    };
    let (text, [names, tables]) = unmark(
        "\u{1}0\u{2} \u{1d}[1] = \u{1}1\u{2}, [2] = \u{1}2\u{2}, [3] = \u{1d}}} \u{1}8\u{2}",
        &marked,
        None,
    );
    assert_eq!(
        text,
        "Workspace {[1] = \"a\u{1}b\", [2] = Main, [3] = {}} \u{1}8\u{2}"
    );
    assert_eq!(tables, [[10, 1, 2], [42, 0, 3]]);
    assert_eq!(names, [[0, 9, 7], [30, 4, 9]]);
}
