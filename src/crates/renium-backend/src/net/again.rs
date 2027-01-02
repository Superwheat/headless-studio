//! Roblox can't answer just now and says so, with a status of 500 to 599.
//!
//! Studio asks for most things once more, after three seconds and longer, and for some never: one
//! such answer about whether the account may open it, and a published place doesn't open. Two in a
//! row, and it goes without its plugins, a player without its looks. So `hold` asks again by itself.
//! Until it is clear whether it does, such an answer stays here, because what Studio once got of it
//! would stand before the next one.
use super::*;
use std::collections::BTreeMap;
use std::sync::MutexGuard;

/// Before the second try. Each further one waits twice as long.
const FIRST: Duration = Duration::from_millis(500);
/// How long one request is asked again.
const PATIENCE: Duration = Duration::from_secs(8);
/// What was asked for so long goes back to Studio at once for the next minute, and is not told of again
/// for ten.
const TIRED: Duration = Duration::from_secs(60);
const TOLD: Duration = Duration::from_secs(600);

struct Waiting {
    handle: usize,
    since: Instant,
    tries: u32,
    /// When it goes out again, until it has.
    next: Option<Instant>,
}

pub struct Later {
    waiting: Vec<Waiting>,
    /// What Roblox couldn't answer in the end, and when.
    tired: Vec<(Vec<u8>, Instant)>,
    /// For whoever drives Studio.
    pub said: Option<String>,
}

impl Later {
    pub const fn new() -> Self {
        Self {
            waiting: Vec::new(),
            tired: Vec::new(),
            said: None,
        }
    }

    /// Since when it has been asked again, and how often.
    pub fn forget(&mut self, handle: usize) -> Option<(Instant, u32)> {
        let i = self.waiting.iter().position(|w| w.handle == handle)?;
        let w = self.waiting.remove(i);
        Some((w.since, w.tries))
    }

    /// Whether a request that got this answer goes out again instead of back to Studio.
    pub fn keeps(
        &mut self,
        handle: usize,
        url: &[u8],
        status: u32,
        tried: Option<(Instant, u32)>,
        now: Instant,
    ) -> bool {
        self.tired.retain(|t| now - t.1 < TOLD);
        if status < 500 {
            if !self.tired.is_empty() {
                let question = question(url);
                self.tired.retain(|t| t.0 != question);
            }
            return false;
        }
        let (since, tries) = tried.map_or((now, 1), |(since, tries)| (since, tries + 1));
        let next = now + FIRST * (1 << (tries - 1).min(4));
        let question = question(url);
        let known = self.tired.iter_mut().find(|t| t.0 == question);
        if tries == 1 && known.as_ref().is_some_and(|t| now - t.1 < TIRED) {
            return false;
        }
        if next - since < PATIENCE {
            let next = Some(next);
            self.waiting.push(Waiting {
                handle,
                since,
                tries,
                next,
            });
            return true;
        }
        if let Some(known) = known {
            known.1 = now;
            return false;
        }
        self.tired.push((question, now));
        self.said = Some(format!(
            "{} answered {status} to all of {tries} tries in {} s. What was asked for is missing.",
            String::from_utf8_lossy(host_of(url)),
            (now - since).as_secs().max(1)
        ));
        false
    }

    /// One that is to go out again.
    pub fn due(&mut self, now: Instant) -> Option<usize> {
        let w = (self.waiting.iter_mut()).find(|w| w.next.is_some_and(|at| now >= at))?;
        w.next = None;
        Some(w.handle)
    }

    pub fn next(&self) -> Option<Instant> {
        self.waiting.iter().filter_map(|w| w.next).min()
    }

    pub fn handles(&self) -> impl Iterator<Item = usize> {
        self.waiting.iter().map(|w| w.handle)
    }
}

/// The same question about something else: the address without what has a number in it.
fn question(url: &[u8]) -> Vec<u8> {
    let path = url.split(|&b| b == b'?').next().unwrap_or_default();
    let words = path.split(|&b| b == b'/');
    let words = words.filter(|word| !word.iter().any(u8::is_ascii_digit));
    words.collect::<Vec<_>>().join(&b'/')
}

const HEADER_DATA: u32 = 10029;
const WRITE_FUNCTION: u32 = 20011;
const WRITE_DATA: u32 = 10001;

type Take = unsafe extern "C" fn(*mut u8, usize, usize, usize) -> usize;

#[derive(Default)]
struct Answer {
    /// Studio's functions for a line of the header and for the rest, and what each of them gets.
    to: [(usize, usize); 2],
    /// Studio has named the certificates it trusts.
    trusts: bool,
    /// It is asked for something that may be asked for again.
    ours: bool,
    /// What came of an answer that Studio may never see, in the order of the calls.
    kept: Option<Vec<(usize, Box<[u8]>)>>,
}

static ANSWERS: Mutex<BTreeMap<usize, Answer>> = Mutex::new(BTreeMap::new());

fn answers() -> MutexGuard<'static, BTreeMap<usize, Answer>> {
    ANSWERS.lock().unwrap_or_else(|e| e.into_inner())
}

/// What curl gets in the place of what Studio sets.
pub fn set(handle: usize, option: u32, arg: usize) -> usize {
    let (part, data) = match option {
        machine::HEADER_FUNCTION => (0, false),
        HEADER_DATA => (0, true),
        WRITE_FUNCTION => (1, false),
        WRITE_DATA => (1, true),
        super::CURLOPT_CAINFO => {
            answers().entry(handle).or_default().trusts = arg != 0;
            return arg;
        }
        _ => return arg,
    };
    if !hold::on() {
        return arg;
    }
    let mut answers = answers();
    let to = &mut answers.entry(handle).or_default().to[part];
    if data {
        to.1 = arg;
        handle
    } else {
        to.0 = arg;
        [header as Take, body][part] as usize
    }
}

/// Whether it can trust anybody. What Studio asks first names no certificates yet.
pub fn trusts(handle: usize) -> bool {
    answers().get(&handle).is_some_and(|answer| answer.trusts)
}

/// The handle got a new address.
pub fn asks(handle: usize, ours: bool) {
    if let Some(answer) = answers().get_mut(&handle) {
        (answer.ours, answer.kept) = (ours, None);
    }
}

/// Whatever came for it is of no use any more.
pub fn forget(handle: usize) {
    if let Some(answer) = answers().get_mut(&handle) {
        answer.kept = None;
    }
}

/// Studio gets the answer after all.
///
/// # Safety
/// The request is done and Studio still has it.
pub unsafe fn give(handle: usize) {
    let (to, kept) = match answers().get_mut(&handle) {
        Some(answer) => (answer.to, answer.kept.take()),
        None => return,
    };
    for (part, data) in kept.into_iter().flatten() {
        // SAFETY: Studio's own function and what it wants to be given, on the thread that calls it.
        unsafe { forward(to[part], data.as_ptr().cast_mut(), data.len()) };
    }
}

unsafe fn forward((function, user): (usize, usize), data: *mut u8, n: usize) -> usize {
    if function == 0 {
        return n;
    }
    // SAFETY: caller contract.
    unsafe {
        let function: Take = std::mem::transmute(function);
        function(data, 1, n, user)
    }
}

unsafe extern "C" fn header(data: *mut u8, size: usize, count: usize, handle: usize) -> usize {
    // SAFETY: the caller's own arguments.
    unsafe { take(0, data, size * count, handle) }
}

unsafe extern "C" fn body(data: *mut u8, size: usize, count: usize, handle: usize) -> usize {
    // SAFETY: the caller's own arguments.
    unsafe { take(1, data, size * count, handle) }
}

unsafe fn take(part: usize, data: *mut u8, n: usize, handle: usize) -> usize {
    let to = {
        let mut answers = answers();
        let Some(answer) = answers.get_mut(&handle) else {
            return n;
        };
        if n != 0 && answer.ours {
            // SAFETY: curl's n bytes, a whole line for the header.
            let data = unsafe { std::slice::from_raw_parts(data, n) };
            if part == 0 && data.starts_with(b"HTTP/") {
                let status = data.split(|&b| b == b' ').nth(1);
                answer.kept = (status.is_some_and(|s| s.starts_with(b"5"))).then(Vec::new);
            }
            if let Some(kept) = &mut answer.kept {
                kept.push((part, data.into()));
                return n;
            }
        }
        answer.to[part]
    };
    // SAFETY: Studio's own function with what it set for it.
    unsafe { forward(to, data, n) }
}

#[test]
fn studio_gets_only_the_last_answer() {
    static GOT: Mutex<Vec<(usize, String)>> = Mutex::new(Vec::new());
    unsafe extern "C" fn got(data: *mut u8, size: usize, n: usize, user: usize) -> usize {
        // SAFETY: what this test gives it.
        let text = unsafe { std::slice::from_raw_parts(data, size * n) };
        let text = String::from_utf8_lossy(text).into_owned();
        GOT.lock().unwrap().push((user, text));
        size * n
    }
    const HANDLE: usize = 0x5A5A_0000;
    let to = [(got as Take as usize, 1), (got as Take as usize, 2)];
    let answer = Answer {
        to,
        ..Default::default()
    };
    answers().insert(HANDLE, answer);
    let comes = |status: &str, text: &str| {
        let status = format!("{status}\r\n");
        for (part, text) in [(0, &*status), (0, "\r\n"), (1, text)] {
            // SAFETY: a text of this test's.
            let n = unsafe { take(part, text.as_ptr().cast_mut(), text.len(), HANDLE) };
            assert_eq!(n, text.len());
        }
        std::mem::take(&mut *GOT.lock().unwrap())
    };
    let given = || {
        // SAFETY: the function above.
        unsafe { give(HANDLE) };
        std::mem::take(&mut *GOT.lock().unwrap())
    };
    // Somebody else's goes to the game as it comes.
    let bad = comes("HTTP/2 503 ", "later");
    assert_eq!(bad.len(), 3);
    assert_eq!(bad[2], (2, "later".to_owned()));
    asks(HANDLE, true);
    assert!(comes("HTTP/2 503 ", "later").is_empty());
    // It is asked for again and comes.
    forget(HANDLE);
    let good = comes("HTTP/1.1 200 OK", "here");
    assert_eq!(good[0], (1, "HTTP/1.1 200 OK\r\n".to_owned()));
    assert_eq!(good[2], (2, "here".to_owned()));
    assert!(given().is_empty());
    // Or it isn't any more.
    assert!(comes("HTTP/2 503 ", "later").is_empty());
    assert_eq!(given(), bad);
    assert!(given().is_empty());
}

#[test]
fn roblox_is_asked_again_for_eight_seconds() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut later = Later::new();
    let url = |n| format!("https://groups.roblox.com/v2/groups/{n}/users?limit=9");
    let mut now = 0;
    let mut tried = None;
    for pause in [500, 1000, 2000, 4000] {
        assert!(later.keeps(1, url(1).as_bytes(), 503, tried, at(now)));
        assert_eq!(later.next(), Some(at(now + pause)));
        now += pause;
        assert_eq!(
            (later.due(at(now - 1)), later.due(at(now))),
            (None, Some(1))
        );
        assert_eq!((later.due(at(now)), later.next()), (None, None));
        tried = later.forget(1);
    }
    assert!(!later.keeps(1, url(1).as_bytes(), 503, tried, at(now)));
    let said = later.said.take().unwrap();
    assert!(said.starts_with("groups.roblox.com answered 503 to all of 5 tries in 7 s."));
    // Studio hears of the next like it at once, and nobody a second time.
    assert!(!later.keeps(2, url(2).as_bytes(), 500, None, at(now + 59_999)));
    assert!(later.keeps(2, url(2).as_bytes(), 500, None, at(now + 60_000)));
    tried = later.forget(2);
    assert!(!later.keeps(2, url(2).as_bytes(), 500, tried, at(now + 68_000)));
    assert_eq!(later.said, None);
    assert!(later.keeps(3, b"https://groups.roblox.com/v1/roles", 502, None, at(now)));
    // One answer, and it is asked again as before.
    assert!(!later.keeps(4, url(4).as_bytes(), 404, None, at(now + 68_001)));
    assert!(later.keeps(5, url(5).as_bytes(), 503, None, at(now + 68_002)));
}
