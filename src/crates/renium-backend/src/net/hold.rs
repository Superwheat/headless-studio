//! A line that breaks is a silent one to Studio.
//!
//! Studio sits out a line on which nothing comes: after 20 s of that every file and answer still
//! arrived. Where it fails aloud (no address for a name, a refused or a reset connection) Studio
//! tries once more within two seconds and then goes without. 15 s of that while a place loaded left
//! a fifth of its picture wrong for as long as the place was open. Such a request now stays with
//! curl's others in Studio's eyes and goes out again once its server can be reached.
//!
//! Only what is safe to ask twice: a request that never left, or one without an answer that only reads
//! or puts a place there. Nothing about the sign-in waits here but the public question where that is:
//! it can be the first of a start, and Studio ends itself where it fails.
use super::*;
use renium_ipc::{FIRST_QUESTIONS, LoginWait, TEST_QUESTION, UNTRUSTED};

/// How long after its server went a request waits.
const PATIENCE: Duration = Duration::from_secs(30);
/// Studio never asks again for a file that failed, not even in the next test. So one waits for as
/// long as nothing of Roblox's can be reached. Where only its own server can't, it has this long, or
/// `PATIENCE` if that server never answered: a network may shut it out for good, also by its name, and
/// Roblox's own had no address for a whole country.
const FILES: Duration = Duration::from_secs(120);
/// But one that had an address before has one. Without it, it is the line or whoever knows the
/// addresses, and the others answer for as long as their connections stay open.
const NAMELESS: Duration = Duration::from_secs(600);
/// A player has no character until its looks are there or fail.
const LOOKS: Duration = Duration::from_secs(5);
/// Between two tries to reach a server.
const FIRST: Duration = Duration::from_millis(250);
const LAST: Duration = Duration::from_secs(2);
/// Whoever drives Studio hears of a line that was down for this long.
const NEWS: Duration = Duration::from_secs(5);
/// Less than the 18 s for which renewals.rs tries in vain before Studio asks it again.
const WORKS: Duration = Duration::from_secs(15);

const DONE: i32 = 1;
const NO_ADDRESS: i32 = 6;
const TIMED_OUT: i32 = 28;
/// No address of a proxy or a server, no connection, an HTTP/2 or TLS fault, nothing came, sending
/// or receiving failed, and an HTTP/2 stream's fault. A certificate that is refused isn't among them.
const FAILED: [i32; 9] = [5, NO_ADDRESS, 7, 16, 35, 52, 55, 56, 92];

const URL: u32 = 0x100001;
const METHOD: u32 = 0x10003A;
const STATUS: u32 = 0x200002;
const SENT: u32 = 0x20000C;
/// Microseconds until the request itself could go out, with the connection there. 0 if it never could.
const BEGUN: u32 = 0x600035;
/// What a proxy answered when it was asked for a way to the server.
const PROXY: u32 = 0x200016;

/// curl's `CURLMsg`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Message {
    kind: i32,
    handle: usize,
    result: i32,
}

type Finished = unsafe extern "C" fn(usize, *mut i32) -> *const Message;
type Handle = unsafe extern "C" fn(usize, usize) -> i32;
type Info = unsafe extern "C" fn(usize, u32, *mut usize) -> i32;

static FINISHED: AtomicUsize = AtomicUsize::new(0);
static REMOVE: AtomicUsize = AtomicUsize::new(0);
static ADD: AtomicUsize = AtomicUsize::new(0);
static INFO: AtomicUsize = AtomicUsize::new(0);
static SET: AtomicUsize = AtomicUsize::new(0);

/// # Safety
/// The manifest's places in the mapped host image, which has not started yet.
pub unsafe fn install(base: usize, rules: &Rules) {
    if rules.web_done.is_empty() || !Speed::BrokenLine.on() {
        return;
    }
    INFO.store(base + rules.web_info as usize, Release);
    SET.store(base + rules.web_set as usize, Release);
    // SAFETY: caller contract.
    unsafe {
        let to = |at: u32, hook, genuine| {
            crate::frame::redirect_call(base, base + at as usize, hook, genuine)
        };
        to(rules.web_add, add as *const () as usize, &ADD);
        to(rules.web_cancel, cancel as *const () as usize, &REMOVE);
        for &at in &rules.web_done {
            to(at, finished as *const () as usize, &FINISHED);
        }
        if rules.web_h2 != 0 {
            ping::install(base + rules.web_h2 as usize);
        }
        linked::install(base, rules);
    }
}

struct Server {
    name: Box<[u8]>,
    /// It has answered in this process.
    known: bool,
    /// Since when it can't be reached.
    gone: Option<Instant>,
    /// It had no address at last.
    unnamed: bool,
    /// Since then Studio went without a file of its.
    missed: bool,
    /// The proxy's own answer in place of a way there, or 0.
    refusal: u32,
    next: Instant,
    pause: Duration,
    /// Another server of Roblox's answers since then, so it isn't the line.
    alone: Option<Instant>,
    /// The one request that tries whether it is back.
    tries: usize,
}

#[derive(Clone, Copy)]
enum Kind {
    File,
    Other(Duration),
}

struct Held {
    server: usize,
    kind: Kind,
    message: Message,
    /// It is with curl again.
    out: bool,
}

struct Line {
    servers: Vec<Server>,
    held: Vec<Held>,
    given: Message,
    /// A file never came because of the line.
    lost: bool,
    /// When one of Roblox's services answered last.
    heard: Option<Instant>,
    /// Since when the line is down, as was said.
    told: Option<Instant>,
    /// A server that was away has answered since then.
    again: bool,
    /// When it was said last that it is back.
    calm: Option<Instant>,
    /// What Roblox couldn't answer.
    later: again::Later,
}

static LINE: Mutex<Line> = Mutex::new(Line {
    servers: Vec::new(),
    held: Vec::new(),
    given: Message {
        kind: 0,
        handle: 0,
        result: 0,
    },
    lost: false,
    heard: None,
    told: None,
    again: false,
    calm: None,
    later: again::Later::new(),
});

fn line_now() -> std::sync::MutexGuard<'static, Line> {
    LINE.lock().unwrap_or_else(|e| e.into_inner())
}

/// What a request does at its server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Does {
    /// It only asks, or it says what Studio does for Roblox's own counts.
    Read,
    /// It puts something to what it says. The second time only makes one more equal version.
    Set,
    Change,
}

/// A place, a model or a plugin that is there already.
const UPLOADS: &[u8] = b"https://apis.roblox.com/assets/user-auth/v1/assets/";

/// It takes something to Roblox, one that is new as well.
pub fn is_upload(url: &[u8]) -> bool {
    url.starts_with(&UPLOADS[..UPLOADS.len() - 1])
}

fn does(method: &[u8], url: &[u8]) -> Does {
    let to = |known: &[&[u8]]| known.iter().any(|known| url.starts_with(known));
    match method {
        b"GET" | b"HEAD" => Does::Read,
        b"POST" if only_asks(url) => Does::Read,
        b"POST"
            if to(&[
                b"https://apis.roblox.com/experience-signals-ingest/",
                b"https://apis.roblox.com/user-heartbeats-api/",
                b"https://apis.roblox.com/realtime-replay-api/",
                // `getOrCreatePrivateUserId`
                b"https://apis.roblox.com/private-users-service/",
            ]) =>
        {
            Does::Read
        }
        // Which packages are in a place, and what Studio keeps for its user.
        b"POST" | b"PUT" | b"PATCH"
            if to(&[
                b"https://apis.roblox.com/packages-api/v1/places/",
                b"https://apis.roblox.com/studio-user-settings/v1/user/studiodata/",
            ]) =>
        {
            Does::Set
        }
        b"PATCH" if to(&[UPLOADS, b"https://develop.roblox.com/"]) => Does::Set,
        _ => Does::Change,
    }
}

/// What curl says about a finished request.
struct Request<'a> {
    url: &'a [u8],
    does: Does,
    sent: bool,
    /// Of its answer, or 0.
    status: u32,
    refusal: u32,
    /// Its connection broke because nothing got through any more.
    lost: bool,
}

impl<'a> Request<'a> {
    /// # Safety
    /// A handle of curl's that has just finished. The address lives as long as the handle keeps it.
    unsafe fn of(handle: usize) -> Self {
        // SAFETY: curl writes a pointer or a long.
        let get = |what| unsafe {
            let info: Info = std::mem::transmute(INFO.load(Acquire));
            let mut out = 0usize;
            info(handle, what, &mut out);
            out
        };
        // SAFETY: a text of curl's, or null.
        let text = |at: usize| unsafe { (at != 0).then(|| CStr::from_ptr(at as _).to_bytes()) };
        let refusal = Some(get(PROXY) as u32).filter(|answer| answer / 100 != 2);
        let refusal = refusal.unwrap_or_default();
        // The question to the proxy counts as sent as well.
        let sent = get(SENT) as u32 != 0 && get(BEGUN) != 0 && refusal == 0;
        let url = text(get(URL)).unwrap_or_default();
        Self {
            url,
            does: does(text(get(METHOD)).unwrap_or_default(), url),
            sent,
            // Before a big upload the server only says to go on, with a 100.
            status: Some(get(STATUS) as u32).filter(|&s| s >= 200).unwrap_or(0),
            refusal,
            lost: false,
        }
    }
}

/// All that curl has for this server.
fn open(server: &[u8], mut look: impl FnMut(usize, Request)) {
    if INFO.load(Acquire) == 0 {
        return;
    }
    share::each(|handle| {
        // SAFETY: nobody takes it from curl or frees it before `share` has let go of it.
        let request = unsafe { Request::of(handle) };
        if host_of(request.url).eq_ignore_ascii_case(server) {
            look(handle, request);
        }
    });
}

/// The most that anything curl has for this server does there.
pub fn asked(server: &[u8]) -> Option<Does> {
    let mut most = None;
    open(server, |_, request| most = most.max(Some(request.does)));
    most
}

/// Whether the last upload that Studio heard of ended with its connection.
static UPLOAD_CUT: AtomicBool = AtomicBool::new(false);

pub fn upload_cut() -> bool {
    UPLOAD_CUT.load(Relaxed)
}

fn ends(host: &[u8], name: &[u8]) -> bool {
    host.len() > name.len() && host[host.len() - name.len()..].eq_ignore_ascii_case(name)
}

/// Which of the two an engine is sent to depends on where it is.
pub fn has_files(host: &[u8]) -> bool {
    ends(host, b".rbxcdn.com") || host.eq_ignore_ascii_case(b"contentdelivery.roblox.com")
}

/// What only hands out files or says where they are, also where it is asked with a POST.
pub fn is_file(url: &[u8]) -> bool {
    let host = host_of(url);
    has_files(host)
        || host.eq_ignore_ascii_case(b"assetdelivery.roblox.com")
        || url.starts_with(b"https://thumbnails.roblox.com/v1/batch")
}

/// The user whose looks are asked for there. A player has no character until they come or fail.
fn whose_looks(url: &[u8]) -> Option<u64> {
    let (path, asks) = std::str::from_utf8(url).ok()?.split_once('?')?;
    let user = asks.split('&').find_map(|ask| ask.strip_prefix("userId="));
    user.filter(|_| path.contains("/avatar/avatar-fetch"))?
        .parse()
        .ok()
}

fn is_ours(host: &[u8]) -> bool {
    ends(host, b".roblox.com") || ends(host, b".rbxcdn.com")
}

/// Whether curl's requests come by here.
pub fn on() -> bool {
    INFO.load(Acquire) != 0
}

/// One of Roblox's, and nothing about the sign-in.
pub fn may_ask_again(url: &[u8]) -> bool {
    is_ours(host_of(url)) && !is_sign_in(url)
}

fn is_sign_in(url: &[u8]) -> bool {
    let host = host_of(url);
    [&b"auth.roblox.com"[..], b"www.roblox.com"].contains(&host)
        || contains_ci(url, b"/oauth/") && !is_where(url)
        || contains_ci(url, b"auth-token-service")
}

/// The question where to sign in. The processes of a test ask it, too.
fn is_where(url: &[u8]) -> bool {
    url == FIRST_QUESTIONS[TEST_QUESTION].as_bytes()
}

impl Server {
    fn back(&mut self) {
        (self.gone, self.alone, self.pause) = (None, None, FIRST);
        self.missed = false;
    }

    /// It can't be reached, and neither can the others.
    fn down(&self) -> bool {
        self.gone.is_some() && self.alone.is_none()
    }

    /// When something of that kind has waited long enough.
    fn over(&self, kind: Kind) -> Option<Instant> {
        match kind {
            Kind::File if !self.known => self.alone.map(|at| at + PATIENCE),
            Kind::File if self.unnamed => self.alone.map(|at| at + NAMELESS),
            Kind::File => self.alone.map(|at| at + FILES),
            Kind::Other(patience) => self.gone.map(|gone| gone + patience),
        }
    }
}

impl Line {
    fn server(&mut self, name: &[u8], now: Instant) -> usize {
        if let Some(i) = (self.servers.iter()).position(|s| s.name.eq_ignore_ascii_case(name)) {
            return i;
        }
        self.servers.push(Server {
            name: name.into(),
            known: false,
            gone: None,
            unnamed: false,
            missed: false,
            refusal: 0,
            next: now,
            pause: FIRST,
            alone: None,
            tries: 0,
        });
        self.servers.len() - 1
    }

    /// What was held of that request.
    fn forget(&mut self, handle: usize) -> Option<Kind> {
        for s in self.servers.iter_mut().filter(|s| s.tries == handle) {
            s.tries = 0;
        }
        let i = (self.held.iter()).position(|h| h.message.handle == handle)?;
        Some(self.held.remove(i).kind)
    }

    fn awaited(&self, server: usize) -> bool {
        self.held.iter().any(|h| h.server == server)
    }

    /// Studio gives the request up.
    fn cancel(&mut self, handle: usize) {
        let held = self.held.iter().find(|h| h.message.handle == handle);
        let server = held.map(|h| h.server);
        self.forget(handle);
        self.later.forget(handle);
        if let Some(i) = server.filter(|&i| self.servers[i].alone.is_some() && !self.awaited(i)) {
            self.servers[i].back();
        }
    }

    /// curl doesn't take it any more.
    fn fails(&mut self, handle: usize) -> *const Message {
        self.later.forget(handle);
        share::ended(handle);
        linked::ended(handle);
        self.given = Message {
            kind: DONE,
            handle,
            result: FAILED[2],
        };
        &self.given
    }

    /// Whether the finished request waits here instead of going back to Studio.
    fn keeps(&mut self, message: Message, request: &Request, now: Instant) -> bool {
        let before = self.forget(message.handle);
        let tried = self.later.forget(message.handle);
        // Studio stands still for these.
        let awaited = linked::ended(message.handle);
        let host = host_of(request.url);
        if host.is_empty() || is_sign_in(request.url) {
            return false;
        }
        let ours = is_ours(host);
        let i = self.server(host, now);
        if message.result == 0 || request.status != 0 {
            if ends(host, b".roblox.com") {
                self.heard = Some(now);
            }
            let s = &mut self.servers[i];
            if let Some(gone) = s.gone.take() {
                self.again = true;
                line(format_args!(
                    "web: {} answers again after {:.1} s",
                    String::from_utf8_lossy(host),
                    (now - gone).as_secs_f32()
                ));
            }
            s.known = true;
            s.back();
            let mut others = 0;
            for i in 0..self.servers.len() {
                // One that nobody waits for may be back as well. If it stayed gone, it would have been
                // for long when the line goes the next time, and nothing would wait for it.
                if ours && self.servers[i].down() {
                    match self.awaited(i) {
                        true => (self.servers[i].alone, others) = (Some(now), others + 1),
                        false => self.servers[i].back(),
                    }
                }
            }
            if others != 0 {
                line(format_args!(
                    "web: {} answers while {others} others are out of reach",
                    String::from_utf8_lossy(host)
                ));
            }
            if !ours || request.does == Does::Change && !is_file(request.url) {
                return false;
            }
            let (handle, url) = (message.handle, request.url);
            return (self.later).keeps(handle, url, request.status, tried, now);
        }
        let file = is_file(request.url);
        // Studio's own limit counts only for what went out. The others were waiting for a connection.
        let late = message.result == TIMED_OUT && (file || !request.sent);
        let twice = !request.sent || request.does < Does::Change || file;
        if !(FAILED.contains(&message.result) || late) || !twice {
            return false;
        }
        // A server of somebody else's may be off on purpose. The line went while it was asked, its
        // name was there before, or nothing of Roblox's can be reached either.
        let away = |s: &Server| {
            ends(&s.name, b".roblox.com") && s.gone.is_some_and(|t| now - t < PATIENCE)
        };
        if !ours
            && !request.lost
            && !(message.result == NO_ADDRESS && self.servers[i].known)
            && !self.servers.iter().any(away)
        {
            return false;
        }
        let kind = before.unwrap_or(if file {
            Kind::File
        } else if whose_looks(request.url).is_some() {
            // The line may have been down for long before a player asks.
            let went = (self.servers.iter().filter(|s| s.down())).filter_map(|s| s.gone);
            let down = went.min().map_or(Duration::ZERO, |at| now - at);
            Kind::Other(LOOKS.saturating_sub(down))
        } else if is_where(request.url) && crate::headless::no_shell() {
            // Whoever started Studio or a test has said how long that may take.
            Kind::Other(NAMELESS)
        } else {
            Kind::Other(PATIENCE)
        });
        if self.servers[i].gone.is_none() {
            line(format_args!(
                "web: {} is out of reach ({})",
                String::from_utf8_lossy(host),
                message.result
            ));
            // One more of theirs is away. What still answered may have been on its way before.
            for s in self.servers.iter_mut().filter(|_| ours) {
                s.alone = None;
            }
        }
        let s = &mut self.servers[i];
        s.gone.get_or_insert(now);
        s.unnamed = message.result == NO_ADDRESS;
        s.refusal = request.refusal;
        if awaited || s.over(kind).is_some_and(|at| now >= at) {
            if file && !awaited {
                (self.lost, s.missed) = (true, true);
            }
            return false;
        }
        if now >= s.next {
            s.next = now + s.pause;
            s.pause = (s.pause * 2).min(LAST);
        }
        self.held.push(Held {
            server: i,
            kind,
            message,
            out: false,
        });
        true
    }

    /// One that has waited long enough, for Studio, or one that is to go out again.
    fn due(&mut self, now: Instant) -> Option<(bool, Message)> {
        let servers = &mut self.servers;
        let over = |s: &Server, h: &Held| s.over(h.kind).is_some_and(|at| now >= at);
        let i = self.held.iter().position(|h| {
            let s = &servers[h.server];
            !h.out && (s.gone.is_none() || over(s, h) || s.tries == 0 && now >= s.next)
        })?;
        let h = &mut self.held[i];
        let s = &mut servers[h.server];
        let message = h.message;
        if s.gone.is_some() && over(s, h) {
            let file = matches!(h.kind, Kind::File);
            (self.lost, s.missed) = (self.lost | file, s.missed | file);
            self.held.remove(i);
            return Some((true, message));
        }
        h.out = true;
        if s.gone.is_some() {
            s.tries = message.handle;
        }
        Some((false, message))
    }

    fn timeout(&self, now: Instant) -> Option<Duration> {
        let when = |h: &Held| {
            let s = &self.servers[h.server];
            if s.gone.is_none() {
                return Some(now);
            }
            let next = (s.tries == 0).then_some(s.next);
            next.into_iter().chain(s.over(h.kind)).min()
        };
        (self.held.iter().filter(|h| !h.out).filter_map(when))
            .chain(self.later.next())
            .chain(linked::next().map(|next| next.0))
            .map(|at| at.saturating_duration_since(now))
            .min()
    }

    fn works(&self, now: Instant) -> bool {
        self.heard.is_some_and(|at| now - at < WORKS) && !self.servers.iter().any(Server::down)
    }

    /// Since when a file waits for the line.
    fn waits(&self) -> Option<Instant> {
        (self.held.iter())
            .filter(|h| matches!(h.kind, Kind::File))
            .filter_map(|h| self.servers[h.server].gone)
            .min()
    }

    /// How many files wait for a server that alone is away, and whether one of `bringing` or another
    /// that is held waits for something else. Where the line was, the servers come back one after the
    /// other, so each has a moment for that.
    fn apart(&self, now: Instant, bringing: &[usize]) -> (usize, bool) {
        let away = |s: &Server| s.alone.is_some_and(|alone| now - alone >= NEWS);
        let files = self.held.iter().filter(|h| matches!(h.kind, Kind::File));
        let (apart, others): (Vec<_>, Vec<_>) = files.partition(|h| away(&self.servers[h.server]));
        let more = |handle| apart.iter().all(|h| h.message.handle != handle);
        let more = !others.is_empty() || bringing.iter().any(|&handle| more(handle));
        (apart.len(), more)
    }

    /// What is new of the line, for whoever drives Studio. One server that is away while others
    /// answer isn't the line: many networks shut out those that only count. A file whose server has
    /// no address waits all the same.
    fn news(&mut self, now: Instant) -> Option<(String, LoginWait)> {
        let down = (self.held.iter().map(|h| (h.kind, &self.servers[h.server])))
            .filter(|(kind, s)| s.down() || s.unnamed && matches!(kind, Kind::File))
            .filter_map(|(_, s)| Some((s.gone?, s)))
            .min_by_key(|s| s.0);
        // While some answer and others don't, it could go on and off many times in a second.
        let calm = self.calm.is_none_or(|at| now - at >= NEWS);
        // Nor does one say anything that answers all the time, as with a way of its own past a proxy.
        let waits = (self.held.iter()).any(|h| self.servers[h.server].gone.is_some());
        let back = self.again || !waits;
        match (down, self.told) {
            (Some((gone, s)), None) if calm && now - gone >= NEWS => {
                (self.told, self.again) = (Some(gone), false);
                let (why, wait) = match s.refusal {
                    0 => (String::new(), LoginWait::Trying),
                    n => (format!(", the proxy answers {n}"), LoginWait::Refused(n)),
                };
                let text = format!(
                    "No connection to {} for {} s{why}. What was asked for goes on once it is back.",
                    String::from_utf8_lossy(&s.name),
                    (now - gone).as_secs()
                );
                Some((text, wait))
            }
            (None, Some(gone)) if back && !self.servers.iter().any(Server::down) => {
                (self.told, self.calm) = (None, Some(now));
                let seconds = (now - gone).as_secs();
                let text = match self
                    .servers
                    .iter()
                    .find(|s| s.missed && s.gone == Some(gone))
                {
                    Some(s) => format!(
                        "{} is still out of reach after {seconds} s. Studio goes on without its files.",
                        String::from_utf8_lossy(&s.name)
                    ),
                    None => format!("The connection is back after {seconds} s."),
                };
                Some((text, LoginWait::Over))
            }
            _ => None,
        }
    }
}

/// Whether this process reaches Roblox just now.
pub fn works() -> bool {
    INFO.load(Acquire) == 0 || line_now().works(Instant::now())
}

/// Whether it is known not to.
pub fn down() -> bool {
    line_now().servers.iter().any(Server::down)
}

/// Studio didn't trust whoever answered last in the place of Roblox's services.
static TRUSTS_NOT: AtomicBool = AtomicBool::new(false);

/// Whether Studio can't start for want of an answer from Roblox.
pub fn unanswered() -> bool {
    TRUSTS_NOT.load(Relaxed) || down()
}

/// How long a file has been waiting for the line, and whether one never came because of it.
pub fn files() -> (Option<Duration>, bool) {
    let line = line_now();
    (line.waits().map(|at| at.elapsed()), line.lost)
}

/// How many files wait for a server that can't be reached while Roblox's others answer, and whether
/// any other is still on its way.
pub fn apart() -> (usize, bool) {
    let line = line_now();
    if line.held.is_empty() {
        return (0, false); // as for nearly every picture
    }
    line.apart(Instant::now(), &share::bringing(line.later.handles()))
}

/// How long the web thread may wait at the most.
pub fn timeout(ms: i32) -> i32 {
    let due = line_now().timeout(Instant::now());
    due.map_or(ms, |d| ms.min(d.as_millis() as i32 + 1))
}

/// In the place of `curl_multi_info_read` where Studio takes what has finished, under its lock.
unsafe extern "C" fn finished(multi: usize, left: *mut i32) -> *const Message {
    // SAFETY: the caller's own arguments.
    let message = unsafe { next(&mut line_now(), multi, left) };
    for (connection, server) in crate::sockets::unsure() {
        let mut request = None;
        open(&server, |handle, _| request = Some(handle));
        if let Some(request) = request {
            // SAFETY: under Studio's lock nobody else is in curl, and what it closed is not among them.
            unsafe { ping::ask(connection, request) };
        }
    }
    // SAFETY: a message for Studio lives until its handle is removed.
    if let Some(m) = unsafe { message.as_ref() } {
        // SAFETY: as above.
        let request = unsafe {
            again::give(m.handle);
            Request::of(m.handle)
        };
        if request.refusal == 0 && crate::headless::no_shell() {
            crate::signin::user_answer(request.url, request.status);
        }
        if request.does == Does::Set && request.url.starts_with(UPLOADS) {
            UPLOAD_CUT.store(m.result != 0, Relaxed);
        }
        if (m.result != 0 || request.status >= 500)
            && let Some(user) = whose_looks(request.url)
        {
            crate::luau::submit(0, crate::luau::Job::Looks(user));
        }
        let not = m.result == UNTRUSTED as i32;
        // Studio's first requests trust nobody on any line, also when they go out again much later.
        if host_of(request.url) == b"apis.roblox.com"
            && (!not || again::trusts(m.handle))
            && TRUSTS_NOT.swap(not, Relaxed) != not
            && crate::headless::no_shell()
        {
            tell(match not {
                true => LoginWait::Refused(UNTRUSTED),
                false => LoginWait::Over,
            });
        }
    } else if crate::headless::no_shell() {
        let (news, tired) = {
            let mut line = line_now();
            (line.news(Instant::now()), line.later.said.take())
        };
        if let Some(text) = tired {
            crate::luau::log::warn(&text);
        }
        if let Some((text, wait)) = news {
            crate::luau::log::warn(&text);
            tell(wait);
        }
    }
    message
}

/// The Output of Studio is heard once a place is there.
fn tell(wait: LoginWait) {
    let _ = crate::worker::send(&renium_ipc::Frame {
        request: 0,
        document: 0,
        revision: 0,
        message: renium_ipc::Message::LoginWaiting(wait),
    });
}

unsafe fn next(line: &mut Line, multi: usize, left: *mut i32) -> *const Message {
    // SAFETY: curl's own functions with its own handles. A message lives until its handle is removed.
    unsafe {
        let genuine: Finished = std::mem::transmute(FINISHED.load(Acquire));
        let remove: Handle = std::mem::transmute(REMOVE.load(Acquire));
        loop {
            let m = genuine(multi, left);
            if m.is_null() {
                break;
            }
            let message = *m;
            share::ended(message.handle);
            let mut request = Request::of(message.handle);
            request.lost = message.result != 0 && crate::sockets::lost(host_of(request.url));
            if message.kind != DONE || !line.keeps(message, &request, Instant::now()) {
                return m;
            }
            remove(multi, message.handle);
        }
        for handle in share::late() {
            if Request::of(handle).status != 0 {
                continue;
            }
            remove(multi, handle);
            if add(multi, handle) != 0 {
                return line.fails(handle);
            }
        }
        if let Some((at, handle)) = linked::next()
            && Instant::now() >= at
        {
            if is_file(Request::of(handle).url) {
                remove(multi, handle);
                return line.fails(handle);
            }
            linked::ended(handle);
        }
        while let Some(handle) = line.later.due(Instant::now()) {
            if add(multi, handle) != 0 {
                return line.fails(handle);
            }
        }
        while let Some((over, message)) = line.due(Instant::now()) {
            // One that can't go out has failed for good.
            if over || add(multi, message.handle) != 0 {
                line.forget(message.handle);
                share::ended(message.handle);
                line.given = message;
                return &line.given;
            }
        }
    }
    std::ptr::null()
}

/// In the place of `curl_multi_add_handle` where Studio hands a request over, under the same lock.
unsafe extern "C" fn add(multi: usize, handle: usize) -> i32 {
    again::forget(handle);
    // SAFETY: the caller's own arguments.
    unsafe {
        if let Some(streams) = share::added(handle) {
            share::set(SET.load(Acquire), multi, streams);
        }
        linked::added(handle);
        let genuine: Handle = std::mem::transmute(ADD.load(Acquire));
        genuine(multi, handle)
    }
}

/// In the place of `curl_multi_remove_handle` where Studio gives a request up, under the same lock.
unsafe extern "C" fn cancel(multi: usize, handle: usize) -> i32 {
    line_now().cancel(handle);
    share::ended(handle);
    linked::ended(handle);
    again::forget(handle);
    // SAFETY: the caller's own arguments. curl doesn't mind one that it no longer has.
    unsafe {
        let genuine: Handle = std::mem::transmute(REMOVE.load(Acquire));
        genuine(multi, handle)
    }
}

/// A request that curl has, for a test.
#[cfg(test)]
pub fn pretend(url: &'static CStr, method: &'static CStr) -> usize {
    unsafe extern "C" fn info(handle: usize, what: u32, out: *mut usize) -> i32 {
        // SAFETY: the two texts below, and room for one of them.
        unsafe {
            let texts = *(handle as *const [&CStr; 2]);
            match what {
                URL => *out = texts[0].as_ptr() as usize,
                METHOD => *out = texts[1].as_ptr() as usize,
                _ => {}
            }
        }
        0
    }
    INFO.store(info as *const () as usize, Release);
    let handle = Box::leak(Box::new([url, method])) as *const _ as usize;
    share::added(handle);
    handle
}

#[cfg(test)]
mod tests {
    use super::*;

    const USER: &str = "https://users.roblox.com/v1/users/1";
    const FILE: &str = "https://c0.rbxcdn.com/1";

    struct Trial {
        line: Line,
        start: Instant,
        refusal: u32,
        lost: bool,
        status: u32,
    }

    impl Trial {
        fn new() -> Self {
            let given = Message {
                kind: 0,
                handle: 0,
                result: 0,
            };
            Self {
                line: Line {
                    servers: Vec::new(),
                    held: Vec::new(),
                    given,
                    lost: false,
                    heard: None,
                    told: None,
                    again: false,
                    calm: None,
                    later: again::Later::new(),
                },
                start: Instant::now(),
                refusal: 0,
                lost: false,
                status: 0,
            }
        }

        /// A read that never left ends after `ms`.
        fn ends(&mut self, ms: u64, handle: usize, result: i32, url: &str) -> bool {
            self.ends_as(ms, handle, result, url, Does::Read, false)
        }

        fn ends_as(
            &mut self,
            ms: u64,
            handle: usize,
            result: i32,
            url: &str,
            does: Does,
            sent: bool,
        ) -> bool {
            let message = Message {
                kind: DONE,
                handle,
                result,
            };
            let request = Request {
                url: url.as_bytes(),
                does,
                sent,
                status: self.status,
                refusal: self.refusal,
                lost: self.lost,
            };
            let now = self.start + Duration::from_millis(ms);
            self.line.keeps(message, &request, now)
        }

        fn due(&mut self, ms: u64) -> Option<(bool, usize)> {
            let now = self.start + Duration::from_millis(ms);
            self.line.due(now).map(|(over, m)| (over, m.handle))
        }

        fn news(&mut self, ms: u64) -> Option<(String, LoginWait)> {
            self.line.news(self.start + Duration::from_millis(ms))
        }

        fn timeout(&self, ms: u64) -> Option<u64> {
            let now = self.start + Duration::from_millis(ms);
            self.line.timeout(now).map(|d| d.as_millis() as u64)
        }
    }

    #[test]
    fn only_what_is_safe_to_ask_twice_waits() {
        let mut t = Trial::new();
        // Somebody else's server may be off. A name that was there and isn't any more means the line.
        let other = "https://example.com/";
        assert!(!t.ends(0, 1, 7, other));
        assert!(!t.ends(0, 1, 6, other));
        assert!(!t.ends(0, 1, 0, other));
        assert!(!t.ends(0, 1, 7, other));
        assert!(t.ends(0, 1, 6, other));
        // Nor is it off if nothing got through any more while it was asked.
        t.lost = true;
        assert!(t.ends_as(0, 1, 56, other, Does::Read, true));
        assert!(!t.ends_as(0, 1, 56, other, Does::Change, true));
        t.lost = false;
        // Neither the sign-in, a refused certificate, nor what may already have done something.
        assert!(!t.ends(0, 2, 7, "https://apis.roblox.com/oauth/v1/token"));
        // Where to sign in is public, and Studio ends itself when it can't learn that at its start.
        assert!(t.ends(0, 9, 7, FIRST_QUESTIONS[TEST_QUESTION]));
        assert!(!t.ends(0, 2, 60, USER));
        assert!(!t.ends_as(0, 2, 56, USER, Does::Change, true));
        assert!(t.ends_as(0, 2, 56, USER, Does::Change, false));
        assert!(t.ends_as(0, 2, 56, USER, Does::Set, true));
        assert!(t.ends(0, 3, 28, FILE));
        // Studio's limit is over: for an answer, or while there was no connection yet.
        assert!(!t.ends_as(0, 4, 28, USER, Does::Read, true));
        assert!(t.ends(0, 4, 28, USER));
        assert!(!t.ends(0, 4, 60, USER));
    }

    #[test]
    fn what_roblox_cannot_answer_is_asked_again() {
        let mut t = Trial::new();
        t.status = 503;
        assert!(t.ends(0, 1, 0, USER) && t.ends(0, 2, 0, FILE));
        assert!(t.ends_as(0, 3, 0, USER, Does::Set, true));
        // The server is there all the same, and neither these nor somebody else's go out again.
        assert!(t.line.works(t.start) && t.news(60_000).is_none());
        assert!(!t.ends_as(0, 4, 0, USER, Does::Change, true));
        assert!(!t.ends(0, 4, 0, "https://example.com/"));
        assert!(!t.ends(0, 4, 0, "https://auth.roblox.com/v2/logout"));
        assert_eq!((t.timeout(0), t.line.later.due(t.start)), (Some(500), None));
        // Where files are is asked with a POST. Studio gives one up.
        let files = "https://assetdelivery.roblox.com/v3/assets/batch";
        assert!(t.ends_as(0, 1, 0, files, Does::Change, true));
        t.line.cancel(1);
        let now = t.start + Duration::from_millis(500);
        let due = [(); 3].map(|_| t.line.later.due(now));
        assert_eq!(due, [Some(2), Some(3), None]);
        t.status = 200;
        assert!(!t.ends(600, 2, 0, FILE));
        t.status = 404;
        assert!(!t.ends(600, 3, 0, USER));
        assert_eq!(t.timeout(600), None);
    }

    #[test]
    fn what_a_request_does() {
        let does = |method: &str, url: &str| does(method.as_bytes(), url.as_bytes());
        let all = "https://users.roblox.com/v1/users";
        assert_eq!(does("POST", all), Does::Read);
        assert_eq!(does("GET", USER), Does::Read);
        assert_eq!(does("POST", &format!("{USER}/status")), Does::Change);
        let experiments = "https://apis.roblox.com/product-experimentation-platform/v1/values";
        assert_eq!(does("POST", experiments), Does::Read);
        let renewal = "https://apis.roblox.com/oauth/v1/token";
        assert_eq!(does("POST", renewal), Does::Change);
        let assets = "https://apis.roblox.com/assets/user-auth/v1/assets";
        assert_eq!(does("PATCH", &format!("{assets}/7")), Does::Set);
        assert_eq!(does("POST", assets), Does::Change);
        let packages = "https://apis.roblox.com/packages-api/v1/places/7/packages";
        assert_eq!(does("POST", packages), Does::Set);
    }

    #[test]
    fn an_old_loss_says_nothing_of_the_next() {
        let mut t = Trial::new();
        // Studio hears of it while nothing can be reached, and nobody asks that server again.
        assert!(t.ends(0, 1, 7, USER) && t.ends(0, 2, 7, FILE));
        assert_eq!(t.due(30_000), Some((true, 1)));
        assert!(!t.ends(31_000, 2, 0, FILE));
        assert!(t.ends(90_000, 3, 7, USER));
        assert_eq!(t.news(94_999), None);
        let (text, _) = t.news(95_000).unwrap();
        assert!(text.contains("users.roblox.com for 5 s. "));
        // Studio gives it up as the others are back, before it is asked for again.
        assert!(!t.ends(96_000, 4, 0, FILE));
        t.line.cancel(3);
        assert!(t.ends(200_000, 5, 7, USER));
        // This time only that one stays away, and the next doesn't wait for it.
        assert!(!t.ends(200_100, 4, 0, FILE));
        assert_eq!(t.due(230_000), Some((true, 5)));
        assert!(!t.ends(231_000, 6, 7, USER));
    }

    #[test]
    fn one_request_at_a_time_tries_each_server() {
        let mut t = Trial::new();
        for handle in 1..=3 {
            assert!(t.ends(0, handle, 7, USER));
        }
        assert!(t.ends(0, 4, 7, FILE));
        assert_eq!((t.timeout(0), t.due(100)), (Some(250), None));
        // Studio gives one up.
        t.line.forget(2);
        assert_eq!(t.due(250), Some((false, 1)));
        assert_eq!(t.due(250), Some((false, 4)));
        assert_eq!(t.due(700), None);
        assert!(t.ends(700, 1, 7, USER));
        assert_eq!((t.timeout(700), t.due(1100)), (Some(500), None));
        assert_eq!(t.due(1200), Some((false, 3)));
        // The rest goes at once when it is back.
        assert!(!t.ends(1300, 3, 0, USER));
        assert_eq!(t.timeout(1300), Some(0));
        assert_eq!((t.due(1300), t.due(1300)), (Some((false, 1)), None));
    }

    #[test]
    fn studio_hears_of_it_in_the_end() {
        let looks = "https://avatar.roblox.com/v2/avatar/avatar-fetch/?placeId=0&userId=12";
        assert_eq!(whose_looks(looks.as_bytes()), Some(12));
        assert_eq!(whose_looks(b"https://users.roblox.com/v1/?userId=12"), None);
        let mut t = Trial::new();
        assert!(t.ends(0, 1, 6, looks) && t.ends(0, 2, 6, USER));
        for (ms, handle) in [(5_000, 1), (30_000, 2)] {
            while let Some((false, n)) = t.due(ms - 1) {
                assert!(t.ends(ms - 1, n, 6, [looks, USER][n - 1]));
            }
            assert_eq!(t.due(ms), Some((true, handle)));
        }
        assert!(t.line.held.is_empty() && !t.line.lost);
        assert!(!t.ends(31_000, 1, 6, USER));
        // One that comes while the line is down waits only for the rest of that time.
        let mut t = Trial::new();
        assert!(t.ends(0, 1, 6, USER) && t.ends(3_000, 2, 6, looks));
        assert_eq!(t.timeout(4_999), Some(0));
        while let Some((false, n)) = t.due(4_999) {
            assert!(t.ends(4_999, n, 6, [USER, looks][n - 1]));
        }
        assert_eq!(t.due(5_000), Some((true, 2)));
        assert!(!t.ends(9_000, 3, 6, looks));
    }

    #[test]
    fn a_file_waits_for_the_line_and_not_for_one_server() {
        let hour = 3_600_000;
        for (known, fault, patience) in [
            (false, 7, 30_000),
            (false, 6, 30_000),
            (true, 7, 120_000),
            (true, 6, 600_000),
        ] {
            let mut t = Trial::new();
            assert!(!known || !t.ends(0, 9, 0, FILE));
            assert!(t.ends(0, 1, fault, FILE) && t.ends(0, 2, fault, FILE));
            assert_eq!(t.due(hour - 1), Some((false, 1)));
            assert!(t.ends(hour - 1, 1, fault, FILE));
            assert_eq!(t.line.waits(), Some(t.start));
            assert!(!t.ends(hour, 3, 0, USER));
            assert_eq!(t.due(hour + patience - 1), Some((false, 2)));
            assert!(t.ends(hour + patience - 1, 2, fault, FILE) && !t.line.lost);
            assert_eq!(t.due(hour + patience), Some((true, 1)));
            assert!(t.line.lost);
        }
    }

    #[test]
    fn a_picture_leaves_out_the_files_of_one_server_that_is_away() {
        let mut t = Trial::new();
        let with = |t: &Trial, ms, curl: &[usize]| {
            (t.line).apart(t.start + Duration::from_millis(ms), curl)
        };
        let apart = |t: &Trial, ms| with(t, ms, &[]).0;
        assert!(t.ends(0, 1, 6, FILE) && t.ends(0, 2, 6, FILE) && t.ends(0, 3, 6, USER));
        // Nothing of theirs answers: it is the line.
        assert_eq!(apart(&t, 9_000), 0);
        assert!(!t.ends(9_000, 3, 0, USER));
        assert_eq!((apart(&t, 13_999), apart(&t, 14_000)), (0, 2));
        // One of these that is asked for again is no other.
        assert_eq!(with(&t, 14_000, &[1]), (2, false));
        assert_eq!(with(&t, 14_000, &[1, 4]), (2, true));
        assert_eq!(t.due(9_000), Some((false, 1)));
        assert_eq!(apart(&t, 14_000), 2);
        assert!(t.news(9_000).is_some() && t.ends(38_999, 1, 6, FILE));
        while let Some((over, _)) = t.due(39_000) {
            assert!(over);
        }
        assert_eq!(apart(&t, 39_000), 0);
        let (text, wait) = t.news(39_000).unwrap();
        assert!(text.starts_with("c0.rbxcdn.com is still out of reach after 39 s."));
        assert!(wait == LoginWait::Over && t.news(60_000).is_none());
        // The next goes back to Studio at once, until it answers.
        assert!(!t.ends(60_000, 4, 6, FILE) && t.line.lost);
        assert!(!t.ends(61_000, 4, 0, FILE) && t.ends(62_000, 4, 6, FILE));
        // The only one is out as its time ends.
        let mut t = Trial::new();
        assert!(t.ends(0, 1, 6, FILE) && !t.ends(1_000, 2, 0, USER));
        assert_eq!(t.due(5_000), Some((false, 1)));
        assert!(t.news(5_000).is_some() && !t.ends(31_000, 1, 6, FILE));
        let (text, _) = t.news(31_000).unwrap();
        assert!(text.contains(" is still out of reach after 31 s."));
    }

    #[test]
    fn an_answer_that_was_on_its_way_does_not_count() {
        let mut t = Trial::new();
        assert!(t.ends(0, 1, 7, FILE) && !t.ends(1, 9, 0, USER));
        assert!(t.line.servers[0].alone.is_some());
        assert!(t.ends(2, 2, 7, USER));
        assert_eq!(t.due(3_600_000), Some((false, 1)));
        assert!(!t.line.lost);
    }

    #[test]
    fn the_line_works_while_one_of_robloxs_answers() {
        let mut t = Trial::new();
        let works = |t: &Trial, ms| t.line.works(t.start + Duration::from_millis(ms));
        assert!(!t.ends(0, 1, 0, "https://example.com/") && !works(&t, 0));
        assert!(!t.ends(0, 1, 0, USER) && works(&t, 14_999) && !works(&t, 15_000));
        assert!(t.ends(1_000, 1, 7, USER) && !works(&t, 1_000));
        assert!(!t.ends(2_000, 1, 0, USER) && works(&t, 2_000));
    }

    #[test]
    fn whoever_drives_studio_hears_of_the_line_once() {
        let mut t = Trial::new();
        assert!(t.ends(0, 1, 6, FILE) && t.ends(1_000, 2, 6, USER));
        assert_eq!(t.news(4_999), None);
        let (text, wait) = t.news(5_000).unwrap();
        assert!(text.contains("c0.rbxcdn.com for 5 s. ") && wait == LoginWait::Trying);
        // The file has no address yet, though somebody answers on a connection that was open.
        assert!(!t.ends(59_000, 2, 0, USER));
        assert_eq!(t.news(60_000), None);
        assert!(!t.ends(61_000, 1, 0, FILE));
        let (text, wait) = t.news(61_000).unwrap();
        assert!(text.ends_with("after 61 s.") && wait == LoginWait::Over);
        assert!(!t.ends(62_000, 2, 0, USER));
        assert_eq!(t.news(62_000), None);
        // Only one of theirs is shut out.
        assert!(t.ends(63_000, 3, 7, "https://ecsv2.roblox.com/"));
        assert!(!t.ends(63_000, 2, 0, USER));
        assert_eq!(t.news(69_000), None);
        t.line.forget(3);
        t.refusal = 407;
        assert!(t.ends(70_000, 1, 56, USER) && t.ends(70_000, 2, 56, FILE));
        let (text, wait) = t.news(75_000).unwrap();
        assert!(text.contains(" 5 s, the proxy answers 407. ") && wait == LoginWait::Refused(407));
        // One that was never away answers.
        assert!(!t.ends(76_000, 3, 0, "https://apis.roblox.com/"));
        assert_eq!(t.news(76_000), None);
        // One of the others does, and right after it the next one fails.
        assert!(!t.ends(77_000, 1, 0, USER) && t.news(77_000).is_some());
        assert!(t.ends(77_100, 1, 7, "https://games.roblox.com/"));
        assert_eq!(t.news(81_999), None);
        assert!(t.news(82_000).is_some());
        // Nobody waits for them any more. One that wasn't asked again yet says nothing of the line.
        t.line.held.clear();
        assert!(!t.ends(83_000, 3, 0, "https://apis.roblox.com/"));
        let (text, _) = t.news(83_000).unwrap();
        assert!(text.starts_with("The connection is back after "));
    }
}
