//! The engine asks Roblox four questions and waits for the answers before it does anything else.
//! They are public and always the same, so this program asks them while the engine's is still being
//! loaded. The engine (net.rs of the backend) picks each answer up here once. If a fetch fails
//! the engine asks Roblox itself, unless Roblox asked it to wait.
use renium_fetch::proxy;
use renium_ipc::{FIRST_QUESTIONS, TEST_QUESTION};
use std::{
    ffi::c_void,
    io::{Read, Result},
    net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs},
    ptr::{null, null_mut},
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, channel},
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::Networking::WinHttp::*;

static DOOR: Mutex<Option<(u16, Instant)>> = Mutex::new(None);
const OPEN: Duration = Duration::from_secs(15);

/// Where the first engine picks the answers up. For one that starts later they are too old.
pub fn port() -> Option<u16> {
    let (port, asked) = DOOR.lock().unwrap().take()?;
    (asked.elapsed() < Duration::from_secs(3)).then_some(port)
}

const HOST: &str = "apis.roblox.com";

/// The proxy that only the network announces, once [`look`] found it.
static ANNOUNCED: Mutex<Option<String>> = Mutex::new(None);

/// `host:port` of the proxy that Windows is set to.
fn set_up() -> Option<String> {
    let set = proxy::of_windows(FIRST_QUESTIONS[2], HOST, false);
    set.or_else(|| ANNOUNCED.lock().unwrap().clone())
}

/// For an engine that doesn't reach Roblox: looks for a proxy that only the network announces, and tells
/// when one leads there that nobody knew of.
pub fn look() -> Receiver<()> {
    let (tell, found) = channel();
    thread::spawn(move || {
        let Some(at) = proxy::of_windows(FIRST_QUESTIONS[2], HOST, true) else {
            return;
        };
        let first = ways(Some(at.clone())).recv_timeout(Duration::from_secs(10));
        let mut known = ANNOUNCED.lock().unwrap();
        if matches!(first, Ok(Some(_))) && known.as_ref() != Some(&at) {
            *known = Some(at);
            let _ = tell.send(());
        }
    });
    found
}

/// `host:port` of the proxy that Windows is set to, where Roblox can only be reached through it.
/// Studio doesn't look there. It goes directly, and so it does here wherever that works. While neither
/// leads to Roblox no place can open, so for up to half a minute it is asked again.
pub fn needed(until: Instant) -> Option<String> {
    let at = set_up()?;
    let until = until.min(Instant::now() + Duration::from_secs(30));
    let again = Duration::from_secs(1);
    loop {
        let answered = ways(Some(at.clone()));
        if let Ok(through) = answered.recv_timeout(Duration::from_secs(6)) {
            // The straight way may only be the slower one.
            return through.filter(|_| answered.recv_timeout(again).is_err());
        }
        if Instant::now() + again >= until {
            return None;
        }
        thread::sleep(again);
    }
}

/// Asks Roblox straight, and through the proxy `at`. The ways that lead there come out, the quickest one
/// first.
fn ways(at: Option<String>) -> Receiver<Option<String>> {
    let started = Instant::now();
    let (tell, answered) = channel();
    for through in [Some(None), at.map(Some)].into_iter().flatten() {
        let tell = tell.clone();
        thread::spawn(move || {
            let direct = WINHTTP_ACCESS_TYPE_NO_PROXY;
            let session = session(match &through {
                Some(at) => proxy::through(NAME, at),
                None => proxy::session(NAME, HOST, direct),
            });
            if public(&session, FIRST_QUESTIONS[2], started).is_some() {
                let _ = tell.send(through);
            }
        });
    }
    answered
}

/// Whether Roblox answers now, on any way that an engine would take. One that only Studio knows has to be
/// tried by it.
pub fn reachable() -> bool {
    let straight = Handle(proxy::session(NAME, HOST, WINHTTP_ACCESS_TYPE_NO_PROXY));
    let answered = ways(set_up());
    straight.0.is_null() || answered.recv_timeout(Duration::from_secs(10)).is_ok()
}

/// What the engine asks for on its way to a place takes 20 to 40 ms per address Windows does not
/// know yet, one after another, and its first answers ten times that. `through` is what was `needed`.
pub fn ask(through: Option<&str>) -> Result<Arc<Tests>> {
    for name in ["clientsettings.roblox.com", "users.roblox.com"] {
        thread::spawn(move || (name, 443).to_socket_addrs().map(drop));
    }
    let door = TcpListener::bind(("127.0.0.1", 0))?;
    let (asked, at) = (Instant::now(), door.local_addr()?);
    *DOOR.lock().unwrap() = Some((at.port(), asked));
    let session = Arc::new(session(match through {
        Some(at) => proxy::through(NAME, at),
        None => proxy::session(NAME, HOST, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY),
    }));
    let (tell, mut answers): (Vec<_>, Vec<_>) = FIRST_QUESTIONS
        .iter()
        .map(|_| channel())
        .map(|(tell, answer)| (tell, Some(answer)))
        .unzip();
    // One line to each server: under Wine the check of a certificate reads 124 others.
    for first in 0..2 {
        let (session, tell) = (session.clone(), tell.clone());
        thread::spawn(move || {
            for n in [first, first + 2] {
                let _ = tell[n].send(public(&session, FIRST_QUESTIONS[n], asked));
            }
        });
    }
    let tests = Arc::new(Tests {
        at,
        session,
        asked,
        pending: Mutex::new(None),
    });
    let live = Arc::downgrade(&tests);
    thread::spawn(move || {
        while live.strong_count() != 0 || answers.iter().any(Option::is_some) {
            let Ok((line, _)) = door.accept() else { break };
            if asked.elapsed() >= OPEN {
                answers.clear();
            }
            let _ = answer(line, |n| {
                if n == TEST_QUESTION
                    && let Some(tests) = live.upgrade()
                    && let Some(batch) = tests.pending.lock().unwrap().as_mut()
                {
                    return batch.take();
                }
                answers.get_mut(n)?.take()
            });
        }
    });
    // A visit of our own ends the wait for an engine that does not come.
    thread::spawn(move || {
        thread::sleep(OPEN);
        TcpStream::connect(at).map(drop)
    });
    Ok(tests)
}

type Answer = Option<Vec<u8>>;

/// One fresh public document for the server and players in a single test.
/// Keep the editor's WinHTTP connection and listener, never a previous answer.
pub struct Tests {
    at: SocketAddr,
    session: Arc<Handle>,
    asked: Instant,
    pending: Mutex<Option<Batch>>,
}

struct Batch {
    started: Instant,
    peers: Vec<Receiver<Answer>>,
}

impl Batch {
    fn take(&mut self) -> Option<Receiver<Answer>> {
        if self.started.elapsed() >= OPEN {
            return None;
        }
        self.peers.pop()
    }
}

impl Tests {
    pub fn prepare(&self, count: usize) {
        if std::env::var("RENIUM_ENGINE_OFF").is_ok_and(|list| {
            list.split(',')
                .any(|s| matches!(s.trim(), "first-answers" | "all"))
        }) {
            return;
        }
        let (tell, peers): (Vec<_>, Vec<_>) = (0..count).map(|_| channel()).unzip();
        let started = Instant::now();
        *self.pending.lock().unwrap() = Some(Batch { started, peers });
        let session = self.session.clone();
        thread::spawn(move || {
            let answer = public(&session, FIRST_QUESTIONS[TEST_QUESTION], started);
            for peer in tell {
                let _ = peer.send(answer.clone());
            }
        });
    }
}

impl Drop for Tests {
    fn drop(&mut self) {
        // Until OPEN the startup timer already wakes the listener.
        if self.asked.elapsed() >= OPEN {
            let _ = TcpStream::connect_timeout(&self.at, Duration::from_millis(100));
        }
    }
}

fn answer(line: TcpStream, take: impl FnOnce(usize) -> Option<Receiver<Answer>>) -> Result<()> {
    // These local GETs have no body. Wait for the entire header before taking
    // an answer, with one second in all while the other questions wait.
    let end = Instant::now() + Duration::from_secs(1);
    let mut head = [0; 64 << 10];
    let mut len = 0;
    while !head[..len].ends_with(b"\r\n\r\n") {
        let Some(left) = end.checked_duration_since(Instant::now()) else {
            return Ok(());
        };
        line.set_read_timeout(Some(left))?;
        let n = (&line).read(&mut head[len..])?;
        if n == 0 {
            return Ok(());
        }
        len += n;
    }
    let asked = head[..len]
        .split(|&b| b == b' ')
        .nth(1)
        .and_then(|path| str::from_utf8(path.strip_prefix(b"/")?).ok()?.parse().ok());
    let Some(n) = asked.filter(|n: &usize| *n < FIRST_QUESTIONS.len()) else {
        return Ok(());
    };
    let Some(answer) = take(n) else {
        return reply(line, n, None);
    };
    // Both ends can wait. Studio may still be reading another answer when
    // a large one fills its socket. Only the first request per address gets here.
    thread::spawn(move || {
        let _ = reply(line, n, answer.recv_timeout(OPEN).ok().flatten());
    });
    Ok(())
}

fn reply(line: TcpStream, n: usize, answer: Answer) -> Result<()> {
    let response = answer.unwrap_or_else(|| {
        http(
            &format!("307 Temporary Redirect\r\nLocation: {}", FIRST_QUESTIONS[n]),
            &[],
        )
    });
    line.set_nodelay(true)?;
    crate::listen::write_reply(&line, &response, Instant::now() + OPEN)
}

fn http(head: &str, body: &[u8]) -> Vec<u8> {
    // In one piece: the second of two waits some 50 ms until the engine confirms the first.
    let mut all = format!(
        "HTTP/1.1 {head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    all.extend_from_slice(body);
    all
}

fn backoff(status: u32, after: &str) -> Answer {
    if after.is_empty() {
        return (status == 429).then(|| http("429 Too Many Requests", &[]));
    }
    Some(http(&format!("{status} Busy\r\nRetry-After: {after}"), &[]))
}

pub(crate) struct Handle(pub(crate) *mut c_void);

// SAFETY: WinHTTP's handles belong to no thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: our own handle, or none.
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

pub(crate) fn set(handle: &Handle, option: u32, value: u32) {
    // SAFETY: each option used here takes four bytes.
    unsafe { WinHttpSetOption(handle.0, option, (&raw const value).cast(), 4) };
}

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// # Safety
/// `at` must be a text that ends in a zero.
pub unsafe fn text(at: *const u16) -> String {
    // SAFETY: caller contract.
    unsafe {
        let len = (0..).take_while(|&i| *at.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(at, len))
    }
}

const NAME: &str = "Renium";

fn session(opened: *mut c_void) -> Handle {
    let session = Handle(opened);
    // SAFETY: plain numbers.
    unsafe { WinHttpSetTimeouts(session.0, 3000, 3000, 5000, 5000) };
    set(
        &session,
        WINHTTP_OPTION_ENABLE_HTTP_PROTOCOL,
        WINHTTP_PROTOCOL_FLAG_HTTP2,
    );
    set(
        &session,
        WINHTTP_OPTION_DECOMPRESSION,
        WINHTTP_DECOMPRESSION_FLAG_GZIP,
    );
    // An IPv6 address without a way there must not take the three seconds.
    set(&session, WINHTTP_OPTION_IPV6_FAST_FALLBACK, 1);
    session
}

// All four answers are JSON objects. Let Studio ask for itself if a gateway
// returned a page or cut the document short under a 200 status.
fn json_answer(body: &[u8]) -> Answer {
    let text = str::from_utf8(body).ok()?;
    if !text.trim_ascii_start().starts_with('{') {
        return None;
    }
    serde_json::from_str::<serde::de::IgnoredAny>(text).ok()?;
    Some(http(
        "200 OK\r\nContent-Type: application/json; charset=utf-8",
        body,
    ))
}

/// What anyone gets from Roblox under this address.
fn public(session: &Handle, url: &str, started: Instant) -> Answer {
    if started.elapsed() >= OPEN {
        return None;
    }
    let (name, path) = url.strip_prefix("https://")?.split_once('/')?;
    let (host, path) = (wide(name), wide(&format!("/{path}")));
    let none = null();
    // SAFETY: each text ends in a zero, and synchronous WinHTTP is done with every buffer when a
    // call returns. A handle that is null makes the next call fail.
    unsafe {
        let server = Handle(WinHttpConnect(session.0, host.as_ptr(), 443, 0));
        let (path, secure) = (path.as_ptr(), WINHTTP_FLAG_SECURE);
        let ask = WinHttpOpenRequest(server.0, none, path, none, none, null(), secure);
        let ask = Handle(ask);
        set(
            &ask,
            WINHTTP_OPTION_DISABLE_FEATURE,
            WINHTTP_DISABLE_COOKIES,
        );
        proxy::sign_in(ask.0, name);
        if WinHttpSendRequest(ask.0, none, 0, null(), 0, 0, 0) == 0
            || WinHttpReceiveResponse(ask.0, null_mut()) == 0
        {
            return None;
        }
        let (mut status, mut size) = (0u32, 4);
        let what = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
        let to = (&raw mut status).cast();
        WinHttpQueryHeaders(ask.0, what, none, to, &mut size, null_mut());
        // Redirecting a rate limit makes a second request immediately. Keep a
        // Retry-After date or delay for Studio's own retry policy.
        if matches!(status, 429 | 503) {
            let mut value = [0u16; 64];
            size = size_of_val(&value) as u32;
            let to = value.as_mut_ptr().cast();
            let what = WINHTTP_QUERY_RETRY_AFTER;
            let ok = WinHttpQueryHeaders(ask.0, what, none, to, &mut size, null_mut());
            let len = if ok == 0 { 0 } else { size as usize / 2 };
            return backoff(status, &String::from_utf16_lossy(&value[..len]));
        }
        let mut body = Vec::new();
        // The receive timeout starts again with each packet. A slow trickle
        // must not keep this thread after the engine has stopped waiting.
        while status == 200 && body.len() < 8 << 20 && started.elapsed() < OPEN {
            // Wine may wait to fill the whole buffer in a single ReadData.
            let (len, mut ready, mut n) = (body.len(), 0, 0);
            if WinHttpQueryDataAvailable(ask.0, &mut ready) == 0 {
                return None;
            }
            let size = ready.clamp(1, 64 << 10);
            body.resize(len + size as usize, 0u8);
            if WinHttpReadData(ask.0, body[len..].as_mut_ptr().cast(), size, &mut n) == 0 {
                break;
            }
            body.truncate(len + n as usize);
            if n == 0 {
                return json_answer(&body);
            }
        }
        None
    }
}

#[test]
fn malformed_startup_answer_goes_back_to_studio() {
    assert!(json_answer(br#" {"version":"1"}"#).is_some());
    assert!(json_answer(br#"{"version":"#).is_none());
    assert!(json_answer(b"<html>").is_none());
}

#[test]
fn each_question_is_answered_once() {
    use std::io::Write;
    let door = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let ready = |body| {
        let (tell, answer) = channel();
        tell.send(body).unwrap();
        Some(answer)
    };
    let (tell, slow) = channel();
    let mut answers = [
        ready(Some(http("200 OK", &vec![b'x'; 6 << 20]))),
        ready(None),
        Some(slow),
        ready(backoff(429, "20")),
    ];
    let at = door.local_addr().unwrap();
    let server = thread::spawn(move || {
        for _ in 0..7 {
            answer(door.accept().unwrap().0, |n| answers[n].take()).unwrap();
        }
    });
    let ask = |n: &str| {
        let mut line = TcpStream::connect(at).unwrap();
        write!(line, "GET /{n} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        line.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        line
    };
    let read = |mut line: TcpStream| {
        let mut text = String::new();
        line.read_to_string(&mut text).unwrap();
        text
    };
    let get = |n| read(ask(n));
    let pending = ask("2");
    // Leave the large answer unread until the next request has been served.
    let download = ask("0");
    assert!(get("0").starts_with("HTTP/1.1 307"));
    let response = read(download);
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_eq!(response.split_once("\r\n\r\n").unwrap().1.len(), 6 << 20);
    tell.send(Some(http("200 OK", b"late"))).unwrap();
    assert!(read(pending).ends_with("late"));
    // An interrupted header must not take the only copy of the retry delay.
    let mut cut = TcpStream::connect(at).unwrap();
    cut.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    cut.write_all(b"GET /3 HTTP/1.1\r\n").unwrap();
    cut.shutdown(std::net::Shutdown::Write).unwrap();
    assert!(read(cut).is_empty());
    assert!(get("3").starts_with("HTTP/1.1 429 Busy\r\nRetry-After: 20\r\n"));
    assert!(backoff(429, "").is_some() && backoff(503, "").is_none());
    assert!(get("1").contains(FIRST_QUESTIONS[1]) && get("9").is_empty());
    server.join().unwrap();
}
