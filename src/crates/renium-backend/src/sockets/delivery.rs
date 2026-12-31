//! A lost TLS greeting can hold up login or a batch of files for a minute. Try just the
//! greeting on another connection to the same address after one second, then two
//! more, then three and so on. For startup services in a test's server and players,
//! try at 350 ms first and then follow that schedule.
//! Studio still does TLS and sends its request once. Winsock has no dup2, so if
//! the second connection wins, translate curl's socket number until close.
//!
//! A connection can also go silent later on, with the requests of up to 64 files on it. Studio
//! waits two minutes, and curl sends the next try on the same connection. Tell curl that it
//! broke instead: what has no answer yet, curl itself sends again on a new one. The same for what
//! else is asked of Roblox, after ten seconds and only while all of it reads, and for a proxy that
//! does not answer when it is asked for a way to a server. Where it could just as well take long, as
//! a publish or somebody else's server may, the server is asked first whether it is there.
use super::*;
use crate::net::hold::{self, Does};
use crate::net::ping;
use std::io::Write;
use std::net::TcpStream;
use std::os::windows::io::{AsRawSocket, FromRawSocket};

static SEND: AtomicUsize = AtomicUsize::new(0);
static RECV: AtomicUsize = AtomicUsize::new(0);

pub(super) fn install(hook: impl Fn(&str, usize, &AtomicUsize)) {
    hook("send", write as *const () as usize, &SEND);
    hook("recv", read as *const () as usize, &RECV);
}

struct Hello {
    socket: SOCKET,
    text: Box<[u8]>,
    due: Instant,
    delay: Duration,
    other: Option<TcpStream>,
    sent: usize,
}

/// A connection that may go silent unnoticed.
struct Quiet {
    socket: SOCKET,
    server: Box<[u8]>,
    /// A proxy was asked for the way there and hasn't answered, so nothing was sent to the server.
    on_the_way: bool,
    /// How long it may go without a word from there.
    limit: i32,
    /// When something last came.
    heard: Instant,
    /// Since when curl waits for it and nothing came, and in which look it last did.
    since: Instant,
    look: u64,
    /// By when all that was sent is there, even on a very slow line, and whether there is no room for
    /// more just now.
    through: Instant,
    full: bool,
    /// curl's connection there if that is HTTP/2, or 0.
    connection: usize,
    /// When the server was asked whether it is there, and whether that has to go out yet.
    asked: Option<Instant>,
    asks: bool,
}

// curl does its I/O on the web thread. Close may come from any thread and
// Winsock can give out the same socket number again immediately afterwards.
struct Web {
    /// Those that a proxy was asked for a way on, with CONNECT or in SOCKS. The greeting comes after.
    proxied: Vec<SOCKET>,
    written: Vec<SOCKET>,
    waiting: Vec<Hello>,
    chosen: Vec<(SOCKET, TcpStream)>,
    quiet: Vec<Quiet>,
    /// Those that curl is to give up, and when the last ones were, of which server and for how many
    /// seconds the first of that kind is waited for.
    silent: Vec<SOCKET>,
    ended: Vec<(Instant, Box<[u8]>, u64)>,
    look: u64,
}

fn web() -> MutexGuard<'static, Web> {
    static WEB_SOCKETS: Mutex<Web> = Mutex::new(Web {
        proxied: Vec::new(),
        written: Vec::new(),
        waiting: Vec::new(),
        chosen: Vec::new(),
        quiet: Vec::new(),
        silent: Vec::new(),
        ended: Vec::new(),
        look: 0,
    });
    WEB_SOCKETS.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn forget(s: SOCKET) {
    let mut web = web();
    watched().retain(|w| w.0 != web.active(s));
    web.proxied.retain(|&x| x != s);
    web.written.retain(|&x| x != s);
    web.waiting.retain(|h| h.socket != s);
    web.chosen.retain(|(old, _)| *old != s);
    web.quiet.retain(|q| q.socket != s);
    web.silent.retain(|&x| x != s);
}

/// curl is about to wait for something from `s`. It does so only for one with open requests.
pub(super) fn waits_for(s: SOCKET) {
    let web = &mut *web();
    if let Some(q) = web.quiet.iter_mut().find(|q| q.socket == s) {
        if q.look + 1 < web.look {
            q.since = Instant::now();
        }
        q.look = web.look;
    }
}

impl Web {
    fn active(&self, s: SOCKET) -> SOCKET {
        instead(&self.chosen, s)
    }

    fn may_go_quiet(&mut self, socket: SOCKET, server: &[u8], on_the_way: bool) {
        let now = Instant::now();
        self.quiet.push(Quiet {
            socket,
            server: server.into(),
            on_the_way,
            limit: SOON,
            heard: now,
            since: now,
            look: self.look,
            through: now,
            full: false,
            connection: 0,
            asked: None,
            asks: false,
        });
    }

    /// Something went over it.
    fn knows(&mut self, s: SOCKET) -> Option<&mut Quiet> {
        let q = self.quiet.iter_mut().find(|q| q.socket == s)?;
        if ping::connection() != 0 {
            q.connection = ping::connection();
        }
        Some(q)
    }
}

/// The connections whose servers are to be asked whether they are there, and those servers.
pub fn unsure() -> Vec<(usize, Box<[u8]>)> {
    let quiet = &mut web().quiet;
    (quiet.iter_mut())
        .filter_map(|q| std::mem::take(&mut q.asks).then(|| (q.connection, q.server.clone())))
        .collect()
}

/// Whether a connection to this server just broke because nothing got through any more.
pub fn lost(server: &[u8]) -> bool {
    (web().ended.iter()).any(|(at, name, _)| {
        name.eq_ignore_ascii_case(server) && at.elapsed() < Duration::from_secs(2)
    })
}

/// curl hears of an error there.
fn fails(s: SOCKET, sends: bool) {
    // SAFETY: this thread's own error number.
    let error = unsafe { WSAGetLastError() };
    if error == WSAEWOULDBLOCK {
        if sends && let Some(q) = web().knows(s) {
            q.full = true;
        }
    } else if [
        WSAENETDOWN,
        WSAENETUNREACH,
        WSAENETRESET,
        WSAECONNABORTED,
        WSAETIMEDOUT,
        WSAEHOSTUNREACH,
    ]
    .contains(&error)
    {
        let mut web = web();
        if let Some(server) = web.knows(s).map(|q| q.server.clone()) {
            web.ended.push((Instant::now(), server, 0));
        }
    }
    // SAFETY: as above.
    unsafe { WSASetLastError(error) };
}

/// curl is to give this one up.
fn given_up(s: SOCKET) -> bool {
    let so = WEB.get() && web().silent.contains(&s);
    if so {
        // SAFETY: this thread's own error number.
        unsafe { WSASetLastError(WSAECONNRESET) };
    }
    so
}

fn instead(chosen: &[(SOCKET, TcpStream)], s: SOCKET) -> SOCKET {
    chosen
        .iter()
        .find(|(old, _)| *old == s)
        .map_or(s, |(_, stream)| stream.as_raw_socket() as SOCKET)
}

fn empty(s: SOCKET) -> bool {
    // SAFETY: looks at one byte and leaves it there.
    unsafe { recv(s, &mut 0, 1, MSG_PEEK) < 0 && WSAGetLastError() == WSAEWOULDBLOCK }
}

pub fn active(s: SOCKET) -> SOCKET {
    if WEB.get() { web().active(s) } else { s }
}

// The server that one complete ClientHello names. Never a proxy connection,
// early data, or any of the messages following the greeting.
fn greeting(data: &[u8]) -> Option<&[u8]> {
    let whole = matches!(data, [22, 3, _, a, b, 1, 0, c, d, ..]
        if u16::from_be_bytes([*a, *b]) as usize + 5 == data.len()
        && u16::from_be_bytes([*c, *d]) as usize + 9 == data.len());
    let name = |at: usize| match &data[at..] {
        [0, 0, 0, a, 0, b, 0, 0, n @ 4..=250, rest @ ..] if [n + 5, n + 3] == [*a, *b] => {
            rest.get(..*n as usize)
        }
        _ => None,
    };
    (0..data.len()).filter(|_| whole).find_map(name)
}

const FILES: [&[u8]; 4] = [
    b"assetdelivery.roblox.com",
    b"fts.rbxcdn.com",
    b"contentdelivery.roblox.com",
    b"thumbnails.roblox.com",
];
const STARTUP: [&[u8]; 4] = [
    b"apis.roblox.com",
    b"users.roblox.com",
    b"auth.roblox.com",
    b"clientsettingscdn.roblox.com",
];

/// Where Studio signs in or waits for news. These stay as they are.
const LEFT: [&[u8]; 3] = [
    b"auth.roblox.com",
    b"www.roblox.com",
    b"realtime-signalr.roblox.com",
];

/// One that a game may ask something.
fn others(server: &[u8]) -> bool {
    server.ends_with(b".roblox.com") && !LEFT.contains(&server)
}

/// The server that a proxy is asked for a way to, with CONNECT or in SOCKS.
fn way_to(data: &[u8]) -> Option<&[u8]> {
    match data {
        [5, 1, 0, 3, n, rest @ ..] => rest.get(..*n as usize),
        _ => data.strip_prefix(b"CONNECT ")?.split(|&b| b == b':').next(),
    }
}

unsafe extern "system" fn write(s: SOCKET, p: *const u8, n: i32, flags: i32) -> i32 {
    if given_up(s) {
        return SOCKET_ERROR;
    }
    // SAFETY: the caller's own arguments.
    let r = unsafe { send(active(s), p, n, flags) };
    if r <= 0 || !WEB.get() {
        if r < 0 && WEB.get() {
            fails(s, true);
        }
        return r;
    }
    let mut web = web();
    if web.written.contains(&s) {
        web.waiting.retain(|h| h.socket != s);
        if let Some(q) = web.knows(s) {
            // Room again shows that the line moves.
            let from = match std::mem::take(&mut q.full) {
                true => Instant::now(),
                false => q.since,
            };
            q.through = q.through.max(from) + Duration::from_secs(1) * r as u32 / SLOW;
        }
        return r;
    }
    // SAFETY: the r bytes just sent.
    let data = unsafe { std::slice::from_raw_parts(p, r as usize) };
    let direct = !web.proxied.contains(&s);
    if data.starts_with(b"CONNECT ") || matches!(data[0], 1 | 5) {
        if direct {
            web.proxied.push(s);
        }
        if let Some(server) = way_to(data).filter(|server| !LEFT.contains(server)) {
            web.may_go_quiet(s, server, true);
        }
        return r;
    }
    web.written.push(s);
    if !signs_in(data) {
        // Without TLS the first line says what it does. `web_timeout` looks after the others.
        let changes = data[0] != 22 && !data.starts_with(b"GET ");
        notice_loss(s, if changes { LATE } else { SOON });
    }
    if r == n
        && let Some(server) = greeting(data)
    {
        let now = Instant::now();
        let files = FILES.contains(&server);
        let (first_ms, next_secs) = if !files && crate::headless::tested() {
            (350, 1)
        } else {
            (1000, 2)
        };
        if direct && (files || STARTUP.contains(&server)) {
            web.waiting.push(Hello {
                socket: s,
                text: data.into(),
                due: now + Duration::from_millis(first_ms),
                delay: Duration::from_secs(next_secs),
                other: None,
                sent: 0,
            });
        }
        if !signs_in(data) {
            web.may_go_quiet(s, server, false);
        }
    }
    r
}

unsafe extern "system" fn read(s: SOCKET, p: *mut u8, n: i32, flags: i32) -> i32 {
    if given_up(s) {
        return SOCKET_ERROR;
    }
    // SAFETY: the caller's own arguments.
    let r = unsafe { recv(active(s), p, n, flags) };
    if r >= 0 && WEB.get() {
        let mut web = web();
        web.waiting.retain(|h| h.socket != s);
        web.quiet.retain(|q| q.socket != s || !q.on_the_way);
        if let Some(q) = web.knows(s) {
            q.heard = Instant::now();
            q.since = q.heard;
        }
    } else if r < 0 && WEB.get() {
        fails(s, false);
    }
    r
}

/// A TLS greeting for a server that signs in.
fn signs_in(first: &[u8]) -> bool {
    [&b"auth.roblox.com"[..], b"www.roblox.com"]
        .iter()
        .any(|name| first.windows(name.len()).any(|w| w == *name))
}

/// Seconds after which a connection is lost if nobody confirms anything there.
const SOON: i32 = 10;
/// The same while something is on its way that must not go out twice. The line may come back, and
/// Studio alone would wait for it as well.
const LATE: i32 = 30;
/// Bytes a second. The server says nothing while a big place comes in, and what is close by may have
/// taken all of it long before.
const SLOW: u32 = 16 << 10;
/// How long a server has to say that it is there.
const ANSWER: Duration = Duration::from_secs(10);

/// When a VPN goes on or a router starts again, the other end of a connection is gone and nobody says
/// so. Linux then repeats what it sent for a quarter of an hour and Windows for twenty seconds, and
/// one that only waits for an answer waits for good. `limit` seconds without a word from there are
/// enough: curl sends what has no answer again on a new connection.
fn notice_loss(s: SOCKET, limit: i32) {
    if !Speed::BrokenLine.on() {
        return;
    }
    for (level, option, value) in [
        (SOL_SOCKET, SO_KEEPALIVE, 1),
        (IPPROTO_TCP, TCP_KEEPIDLE, 5),
        (IPPROTO_TCP, TCP_KEEPINTVL, 1),
        (IPPROTO_TCP, TCP_KEEPCNT, limit - 5),
        (IPPROTO_TCP, TCP_MAXRT, limit),
    ] {
        // SAFETY: a socket of curl's and one number. An older system that lacks one goes without.
        unsafe { setsockopt(s, level, option, (&raw const value).cast(), 4) };
    }
}

fn beside(s: SOCKET) -> Option<TcpStream> {
    let (ip, port) = name(s, getpeername)?;
    if port != 443u16.to_be() {
        return None;
    }
    let to = to(ip, port);
    let len = size_of_val(&to) as i32;
    // SAFETY: one IPv4 address. The stream owns the new socket.
    unsafe {
        let fd = WSASocketW(
            AF_INET as i32,
            SOCK_STREAM,
            IPPROTO_TCP,
            std::ptr::null(),
            0,
            WSA_FLAG_NO_HANDLE_INHERIT | WSA_FLAG_OVERLAPPED,
        );
        if fd == INVALID_SOCKET {
            return None;
        }
        let stream = TcpStream::from_raw_socket(fd as _);
        stream.set_nonblocking(true).ok()?;
        stream.set_nodelay(true).ok()?;
        if windows_sys::Win32::Networking::WinSock::connect(fd, (&raw const to).cast(), len) != 0
            && WSAGetLastError() != WSAEWOULDBLOCK
        {
            return None;
        }
        Some(stream)
    }
}

/// Until the next try, with short waits only while a second socket is open.
pub fn web_timeout(mut ms: i32) -> i32 {
    let Web {
        waiting,
        chosen,
        quiet,
        silent,
        ended,
        look,
        ..
    } = &mut *web();
    let now = Instant::now();
    ended.retain(|(at, ..)| now - *at < Duration::from_secs(60));
    // `waiting` looks after one without an answer to its greeting.
    let greeted = |q: &Quiet| !waiting.iter().any(|h| h.socket == q.socket);
    for i in 0..quiet.len() {
        let waits = |q: &&mut Quiet| q.look == *look && greeted(q);
        let Some(q) = quiet.get_mut(i).filter(waits) else {
            continue;
        };
        // Asking for files twice does no harm, and a proxy has sent nothing on yet.
        let files = FILES.contains(&&*q.server);
        let does = match files || q.on_the_way {
            true => Some(Does::Read),
            false => hold::asked(&q.server),
        };
        let limit = if does == Some(Does::Change) {
            LATE
        } else {
            SOON
        };
        if std::mem::replace(&mut q.limit, limit) != limit {
            notice_loss(instead(chosen, q.socket), limit);
        }
        // Somebody else's, which may take as long as it likes.
        let foreign = !files && !q.on_the_way && !q.server.ends_with(b".roblox.com");
        let asks = q.connection != 0 && (foreign || does == Some(Does::Set));
        let may = files || q.on_the_way || others(&q.server) || asks;
        if !may || does.is_none_or(|does| does == Does::Change) || !Speed::SilentFiles.on() {
            continue;
        }
        // In 113 starts nothing came for 1.1 s at most from the file server, and 1.6 s for a
        // location. A server that is slow for everybody gets twice as long after the second and each
        // later one. After the first the line may only have been away for longer. And one that has a
        // whole place to look through may need a while.
        let first = match does {
            Some(Does::Set) => 30,
            _ if asks => 20,
            _ if files && !q.on_the_way => 3,
            _ => 10,
        };
        let same = |e: &&(Instant, Box<[u8]>, u64)| e.0 <= q.since && e.1 == q.server;
        let before = ended.iter().filter(same).filter(|e| e.2 >= first);
        let times = before.count().saturating_sub(1).min(4);
        let mut due = q.since.max(q.through) + Duration::from_secs(first << times);
        if asks {
            match q.asked.filter(|&at| at > q.since) {
                Some(at) => due = due.max(at + ANSWER),
                None if now < due - ANSWER => due -= ANSWER,
                None => {
                    (q.asked, q.asks) = (Some(now), true);
                    due = now;
                }
            }
        }
        if now < due || q.asks {
            ms = ms.min((due - now).as_millis() as i32 + 1);
            continue;
        }
        // On a busy computer this thread may not have come to read yet.
        if !empty(instead(chosen, q.socket)) {
            continue;
        }
        let (server, on_the_way, since) = (q.server.clone(), q.on_the_way, q.since);
        line(format_args!(
            "web: a connection to {} went silent, asking again on a new one",
            String::from_utf8_lossy(&server)
        ));
        // curl would try its idle ones next, which are as silent if the line was cut, those to
        // other servers too. A new one costs a tenth of a second.
        quiet.retain(|q| {
            let same = q.server == server && q.on_the_way == on_the_way;
            let idle = q.look != *look;
            let keep = !greeted(q) || !idle && (!same || q.heard > since);
            if !keep {
                silent.push(q.socket);
            }
            keep
        });
        ended.push((now, server, first));
        ms = 0;
    }
    *look += 1;
    waiting.retain_mut(|h| {
        if now >= h.due {
            h.other = beside(h.socket);
            h.sent = 0;
            h.due = now + h.delay;
            h.delay += Duration::from_secs(1);
        }
        ms = ms.min((h.due - now).as_millis() as i32 + 1);
        let Some(other) = &mut h.other else {
            return true;
        };
        ms = ms.min(20);
        if h.sent < h.text.len() {
            h.sent += other.write(&h.text[h.sent..]).unwrap_or(0);
            return true;
        }
        let mut kind = [0];
        if other.peek(&mut kind).ok() != Some(1) || kind[0] != 22 {
            return true;
        }
        // Keep an answer on the original if one arrived before curl's next look.
        if empty(h.socket) {
            // SAFETY: both sockets belong to this thread.
            unsafe { WSAEventSelect(h.socket, 0, 0) };
            watched().retain(|w| w.0 != h.socket);
            if !signs_in(&h.text) {
                notice_loss(other.as_raw_socket() as SOCKET, SOON);
            }
            chosen.push((h.socket, h.other.take().unwrap()));
            line(format_args!(
                "web: TLS greeting answered on a second connection"
            ));
        }
        false
    });
    ms
}

/// Translate only during select. The returned sets must name curl's sockets.
pub(super) unsafe fn select(
    read: *mut FD_SET,
    write: *mut FD_SET,
    except: *mut FD_SET,
    timeout: *const TIMEVAL,
    genuine: Select,
) -> Option<i32> {
    // SAFETY: select's arguments. curl finds the error when it reads.
    unsafe {
        let mut n = 0;
        let wanted = sockets(read);
        for i in 0..wanted.len() {
            if web().silent.contains(&wanted[i]) {
                wanted[n] = wanted[i];
                n += 1;
            }
        }
        if n != 0 {
            (*read).fd_count = n as u32;
            for set in [write, except] {
                if !set.is_null() {
                    (*set).fd_count = 0;
                }
            }
            return Some(n as i32);
        }
    }
    let replace = |back| {
        let web = web();
        if web.chosen.is_empty() {
            return false;
        }
        for set in [read, write, except] {
            // SAFETY: select's arguments, with the length Winsock puts there afterwards.
            for s in unsafe { sockets(set) } {
                for (old, stream) in &web.chosen {
                    let new = stream.as_raw_socket() as SOCKET;
                    let (from, to) = if back { (new, *old) } else { (*old, new) };
                    if *s == from {
                        *s = to;
                        break;
                    }
                }
            }
        }
        true
    };
    if !replace(false) {
        return None;
    }
    // SAFETY: caller contract. Winsock ignores its first argument.
    let r = unsafe { genuine(0, read, write, except, timeout) };
    replace(true);
    Some(r)
}

#[cfg(test)]
const TO_FILES: &[u8] = b"\x16\x03\x03\0\x1b\x01\0\0\x17\0\0\0\x13\0\x11\0\0\x0efts.rbxcdn.com";
/// Each test counts the looks of its own.
#[cfg(test)]
static ALONE: Mutex<()> = Mutex::new(());

#[test]
fn a_silent_connection_for_files_breaks_once_curl_waited_for_it() {
    let _alone = ALONE.lock();
    web_thread();
    check_silent(&[TO_FILES]);
    check_silent(&[
        b"\x16\x03\x03\0\x27\x01\0\0\x23\0\0\0\x1f\0\x1d\0\0\x1acontentdelivery.roblox.com",
    ]);
    check_silent(&[b"\x16\x03\x03\0\x22\x01\0\0\x1e\0\0\0\x1a\0\x18\0\0\x15thumbnails.roblox.com"]);
    check_silent(&[b"CONNECT fts.rbxcdn.com:443 HTTP/1.1\r\n\r\n", TO_FILES]);
    check_silent(&[
        b"\x05\x01\0",
        b"\x05\x01\0\x03\x0efts.rbxcdn.com\x01\xbb",
        TO_FILES,
    ]);
}

#[cfg(test)]
fn check_silent(first: &[&[u8]]) {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let a = TcpStream::connect(server.local_addr().unwrap()).unwrap();
    let mut b = server.accept().unwrap().0;
    let s = a.as_raw_socket() as SOCKET;
    let old = |by: u64| {
        let mut web = web();
        let q = web.quiet.iter_mut().find(|q| q.socket == s).unwrap();
        q.since -= Duration::from_secs(by);
        q.through = q.since;
        q.heard = q.heard.min(q.since);
    };
    let mut byte = 0;
    // SAFETY: local test sockets, and room for what is read.
    unsafe {
        for (i, data) in first.iter().enumerate() {
            if i != 0 {
                b.write_all(&[5]).unwrap();
                assert_eq!(read(s, &mut byte, 1, 0), 1);
            }
            let len = data.len() as i32;
            assert_eq!(write(s, data.as_ptr(), len, 0), len);
        }
        // The greeting goes out once more only where no proxy is in between.
        let again = web().waiting.iter().any(|h| h.socket == s);
        assert_eq!(again, first.len() == 1);
        b.write_all(&[22, 1]).unwrap();
        assert_eq!(read(s, &mut byte, 1, 0), 1);
        // Nobody asked for anything.
        web_timeout(999);
        old(60);
        assert_eq!(web_timeout(999), 999);
        // It was idle, so the time begins with the request.
        waits_for(s);
        assert!(web_timeout(9999) > 2000);
        waits_for(s);
        old(2);
        assert!(web_timeout(9999) <= 1001);
        // What comes in time starts it anew.
        assert_eq!(read(s, &mut byte, 1, 0), 1);
        waits_for(s);
        assert!(web_timeout(9999) > 2000);
        waits_for(s);
        old(3);
        // Not if it is only unread.
        b.write_all(&[2]).unwrap();
        assert_eq!(recv(s, &mut byte, 1, MSG_PEEK), 1);
        a.set_nonblocking(true).unwrap();
        assert_eq!(web_timeout(9999), 9999);
        assert_eq!(read(s, &mut byte, 1, 0), 1);
        waits_for(s);
        old(3);
        assert_eq!(web_timeout(9999), 0);
        assert_eq!(read(s, &mut byte, 1, 0), SOCKET_ERROR);
        assert_eq!(WSAGetLastError(), WSAECONNRESET);
        let mut set: FD_SET = std::mem::zeroed();
        (set.fd_count, set.fd_array[0]) = (1, s);
        let none = std::ptr::null_mut();
        unsafe extern "system" fn never(
            _: i32,
            _: *mut FD_SET,
            _: *mut FD_SET,
            _: *mut FD_SET,
            _: *const TIMEVAL,
        ) -> i32 {
            unreachable!()
        }
        assert_eq!(
            select(&mut set, none, none, std::ptr::null(), never),
            Some(1)
        );
        forget(s);
        b.write_all(&[3]).unwrap();
        a.set_nonblocking(false).unwrap();
        assert_eq!((read(s, &mut byte, 1, 0), byte), (1, 3));
    }
}

#[cfg(test)]
fn begun(server: &std::net::TcpListener, first: &[u8]) -> (TcpStream, SOCKET) {
    let a = TcpStream::connect(server.local_addr().unwrap()).unwrap();
    a.set_nonblocking(true).unwrap();
    let s = a.as_raw_socket() as SOCKET;
    // SAFETY: a local test socket.
    unsafe { write(s, first.as_ptr(), first.len() as i32, 0) };
    web().waiting.clear();
    (a, s)
}

#[test]
fn a_proxy_that_does_not_answer_is_asked_again() {
    let _alone = ALONE.lock();
    web_thread();
    let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let ways: [&[u8]; 2] = [
        b"CONNECT example.com:443 HTTP/1.1\r\n\r\n",
        b"\x05\x01\0\x03\x0bexample.com\x01\xbb",
    ];
    for way in ways {
        let (_a, s) = begun(&proxy, way);
        for (secs, broken) in [(9, false), (10, true)] {
            waits_for(s);
            let since = Instant::now() - Duration::from_secs(secs);
            for q in &mut web().quiet {
                (q.heard, q.since, q.through) = (since, since, since);
            }
            assert_eq!(web_timeout(9999) == 0, broken);
        }
        assert_eq!(web().silent, [s]);
        forget(s);
        web().ended.clear();
    }
    let (_a, s) = begun(&proxy, b"CONNECT auth.roblox.com:443 HTTP/1.1\r\n\r\n");
    assert!(web().quiet.is_empty());
    forget(s);
}

#[test]
fn a_silent_connection_for_others_breaks_only_while_they_read() {
    use crate::net::{hold::pretend, share};
    let _alone = ALONE.lock();
    web_thread();
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    const HELLO: &[u8] = b"\x16\x03\x03\0\x1e\x01\0\0\x1a\0\0\0\x16\0\x14\0\0\x11groups.roblox.com";
    let greeted = |hello| begun(&server, hello);
    let (_a, s) = greeted(HELLO);
    // One that heard something since, and two that nobody waits for.
    let (_alive, alive) = greeted(HELLO);
    let (_idle, idle) = greeted(HELLO);
    let (_files, files) = greeted(TO_FILES);
    web_timeout(0);
    let after = |secs| {
        waits_for(s);
        waits_for(alive);
        let since = Instant::now() - Duration::from_secs(secs);
        for q in web().quiet.iter_mut().filter(|q| q.socket != alive) {
            (q.heard, q.since, q.through) = (since, since, since);
        }
        web_timeout(9999)
    };
    const URL: &std::ffi::CStr = c"https://groups.roblox.com/v1/groups/1";
    let limit = || web().quiet.iter().find(|q| q.socket == s).unwrap().limit;
    let read = pretend(URL, c"GET");
    let change = pretend(URL, c"POST");
    assert_eq!((after(60), limit()), (9999, LATE));
    share::ended(change);
    assert!((1..=1001).contains(&after(9)));
    assert_eq!(limit(), SOON);
    assert_eq!(after(10), 0);
    share::ended(read);
    assert_eq!(web().silent, [s, idle, files]);
    // Nothing new goes out there either.
    // SAFETY: a local test socket and one byte.
    assert_eq!(unsafe { write(s, &0, 1, 0) }, SOCKET_ERROR);
    // A place on its way has half a minute, also right after questions that got lost. Only after
    // two like it the next has twice as long.
    let (_place, place) =
        greeted(b"\x16\x03\x03\0\x1f\x01\0\0\x1b\0\0\0\x17\0\x15\0\0\x12develop.roblox.com");
    let ago = |secs| Instant::now() - Duration::from_secs(secs);
    let set = pretend(c"https://develop.roblox.com/v1/places/1", c"PATCH");
    let lost: [&[u64]; 2] = [&[30, 30], &[10, 10, 30]];
    for (lost, secs, broken) in [
        (lost[0], 50, false),
        (lost[1], 29, false),
        (lost[1], 30, true),
    ] {
        let one = |&first| (ago(55), (*b"develop.roblox.com").into(), first);
        web().ended = lost.iter().map(one).collect();
        waits_for(place);
        for q in web().quiet.iter_mut().filter(|q| q.socket == place) {
            (q.heard, q.since, q.through) = (ago(secs), ago(secs), ago(secs));
        }
        assert_eq!(web_timeout(9999) == 0, broken);
    }
    share::ended(set);
    web().ended.clear();
    for s in [s, idle, alive, files, place] {
        forget(s);
    }
    let signs_in: [&[u8]; 2] = [b"auth.roblox.com", b"www.roblox.com"];
    assert!(!signs_in.iter().any(|name| others(name)));
}

#[test]
fn a_server_that_takes_long_is_asked_whether_it_is_there() {
    use crate::net::{hold::pretend, share};
    let _alone = ALONE.lock();
    web_thread();
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let greeted = |hello| begun(&server, hello);
    const OTHER: &[u8] = b"\x16\x03\x03\0\x18\x01\0\0\x14\0\0\0\x10\0\x0e\0\0\x0bexample.com";
    const PLACE: &[u8] = b"\x16\x03\x03\0\x1c\x01\0\0\x18\0\0\0\x14\0\x12\0\0\x0fapis.roblox.com";
    let open = [
        pretend(c"https://example.com/", c"GET"),
        pretend(
            c"https://apis.roblox.com/assets/user-auth/v1/assets/7",
            c"PATCH",
        ),
    ];
    let looks = |s, secs| {
        waits_for(s);
        let by = Duration::from_secs(secs);
        for q in web().quiet.iter_mut().filter(|q| q.socket == s) {
            (q.heard, q.since, q.through) = (q.heard - by, q.since - by, q.through - by);
            q.asked = q.asked.map(|at| at - by);
        }
        web_timeout(99_999)
    };
    // One that can't be asked is waited for.
    let (_a, s) = greeted(OTHER);
    assert_eq!(looks(s, 3600), 99_999);
    forget(s);
    for (hello, rest) in [(OTHER, 10), (PLACE, 20)] {
        let (_a, s) = greeted(hello);
        let one = |web: &mut Web, look: fn(&mut Quiet)| {
            look(web.quiet.iter_mut().find(|q| q.socket == s).unwrap());
        };
        one(&mut web(), |q| {
            (q.connection, q.since, q.through) = (7, Instant::now(), Instant::now());
        });
        assert!((1..=1001).contains(&looks(s, rest - 1)));
        assert!(unsure().is_empty());
        assert_eq!((looks(s, 1), unsure().len(), unsure().len()), (1, 1, 0));
        assert!((9000..=10_001).contains(&looks(s, 0)));
        // It answers, and is asked once more after as long.
        one(&mut web(), |q| q.since = Instant::now());
        assert!(looks(s, rest - 1) > 0 && unsure().is_empty());
        assert_eq!((looks(s, 1), unsure().len()), (1, 1));
        // This time it doesn't, and that the question goes out says nothing.
        // SAFETY: a local test socket and one byte.
        assert_eq!(unsafe { write(s, &0, 1, 0) }, 1);
        assert!((1..=1001).contains(&looks(s, 9)));
        assert_eq!(lost(b"example.com"), hello == PLACE);
        // That byte counts as on its way for a moment.
        assert_eq!((looks(s, 2), web().silent.contains(&s)), (0, true));
        forget(s);
    }
    assert!(lost(b"Example.com") && !lost(b"example.org"));
    web().ended.clear();
    // What is still on its way has its time on a slow line, and the silence begins after it.
    let (a, s) = greeted(PLACE);
    a.set_nonblocking(false).unwrap();
    let mut end = server.incoming().find_map(|b| {
        let b = b.unwrap();
        (b.peer_addr().unwrap() == a.local_addr().unwrap()).then_some(b)
    });
    std::thread::spawn(move || std::io::copy(end.as_mut().unwrap(), &mut std::io::sink()));
    let big = vec![0; 100 * SLOW as usize];
    // SAFETY: a local test socket and what is sent there.
    assert_eq!(
        unsafe { write(s, big.as_ptr(), big.len() as i32, 0) },
        big.len() as i32
    );
    a.set_nonblocking(true).unwrap();
    assert!(looks(s, 129) > 0 && looks(s, 0) <= 1001);
    assert_eq!(looks(s, 1), 0);
    forget(s);
    web().ended.clear();
    open.into_iter().for_each(share::ended);
}

#[test]
fn only_the_greeting_goes_to_both_connections() {
    use std::io::Read;
    let _alone = ALONE.lock();
    web_thread();
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let pair = || {
        let a = TcpStream::connect(server.local_addr().unwrap()).unwrap();
        let b = server.accept().unwrap().0;
        b.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        (a, b)
    };
    let (a, mut first) = pair();
    let (b, mut second) = pair();
    let s = a.as_raw_socket() as SOCKET;
    a.set_nonblocking(true).unwrap();
    assert_eq!(greeting(TO_FILES), Some(&b"fts.rbxcdn.com"[..]));
    const HELLO: &[u8] = b"\x16\x03\x03\0\x1d\x01\0\0\x19\0\0\0\x15\0\x13\0\0\x10users.roblox.com";
    assert_eq!(greeting(&[HELLO, b"request"].concat()), None);
    let mut buf = [0; HELLO.len()];
    // SAFETY: local test sockets and the exact buffer sizes.
    unsafe {
        let send = |b: &[u8]| assert_eq!(write(s, b.as_ptr(), b.len() as i32, 0), b.len() as i32);
        send(HELLO);
        first.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, HELLO);
        // Supply the other connection here since the test server is on a random port.
        web()
            .waiting
            .iter_mut()
            .find(|h| h.socket == s)
            .unwrap()
            .other = Some(b);
        web_timeout(0);
        second.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, HELLO);
        second.write_all(&[22]).unwrap();
        web_timeout(0);
        assert_eq!(read(s, buf.as_mut_ptr(), 1, 0), 1);
        assert_eq!(buf[0], 22);
        send(b"request");
        second.read_exact(&mut buf[..7]).unwrap();
        assert_eq!(&buf[..7], b"request");
        forget(s);
        assert_eq!(active(s), s);
    }
    drop(a);
    assert_eq!(first.read(&mut buf).unwrap(), 0);
}
