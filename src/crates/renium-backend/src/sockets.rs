//! Calls to Winsock that need not reach the system. All engines in one Wine share its server, which
//! has one thread and gets several requests for each.
//!
//! # What the engine's network loop sends to its own process
//!
//! The thread `RBX IoEvLoop` waits in `select` for the UDP sockets of a test. Another thread wakes it
//! with a datagram to a socket of the loop's own, and a Solo's server and client, which share a process,
//! talk over two more. A settled test took 900 requests a second for this alone.
//!
//! Here a wake-up is an event, and a datagram for a socket of this process goes into that socket's
//! queue. What other programs send comes through the real sockets as before; Winsock sets an event for it.
use crate::{speed::Speed, trace::line};
use std::cell::Cell;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::Networking::WinSock::*;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};

mod delivery;
pub(crate) mod relay;
pub use delivery::{active, lost, unsure, web_timeout};

pub type Select =
    unsafe extern "system" fn(i32, *mut FD_SET, *mut FD_SET, *mut FD_SET, *const TIMEVAL) -> i32;
/// An IPv4 address and a port, both as Winsock holds them.
type Address = (u32, u16);
type Wait = unsafe fn(&[HANDLE], u32) -> u32;

const LOCALHOST: u32 = u32::from_ne_bytes([127, 0, 0, 1]);
/// The most a datagram carries.
const LARGEST: usize = 65_507;
/// The loop sends itself so many bytes, whatever they are.
const WAKE: i32 = 16;
/// How long datagrams from here may keep the loop from looking for others.
const LOOK: Duration = Duration::from_millis(5);

/// The loop is at work and looks at its queues before it waits.
const AWAY: u8 = 0;
/// It waits for its events.
const WAITS: u8 = 1;
/// It is in Winsock's `select`, which only a datagram ends.
const SELECTS: u8 = 2;

struct Loop {
    /// The socket it wakes itself with, `INVALID_SOCKET` once that is closed, and its port.
    wake: AtomicUsize,
    port: AtomicU16,
    state: AtomicU8,
    woken: AtomicBool,
    /// Set for a wake-up or a datagram from here, and by Winsock for one from outside.
    events: [usize; 2],
}

struct Port {
    socket: SOCKET,
    of: &'static Loop,
    /// Where it is bound, if that is known and IPv4.
    at: Option<Address>,
    /// The only one it sends to and hears, if it is connected.
    peer: Option<Address>,
    queue: VecDeque<(Address, Box<[u8]>)>,
    inbox: VecDeque<relay::Inbox>,
    socket_first: bool,
    /// How much waits in `queue`, and what the socket may hold.
    held: usize,
    room: usize,
    /// Winsock may have something for it.
    outside: bool,
    /// Datagrams that stayed here, and those that came from outside.
    came: [u64; 2],
}

/// Loops stay for the next one that is made: another thread may still be about to wake it.
static LOOPS: Mutex<Vec<&'static Loop>> = Mutex::new(Vec::new());
static PORTS: Mutex<Vec<Port>> = Mutex::new(Vec::new());

static SEND_TO: AtomicUsize = AtomicUsize::new(0);
static SEND_MSG: AtomicUsize = AtomicUsize::new(0);
static RECV_FROM: AtomicUsize = AtomicUsize::new(0);
static CONNECT: AtomicUsize = AtomicUsize::new(0);
static CLOSE: AtomicUsize = AtomicUsize::new(0);
static EVENT_SELECT: AtomicUsize = AtomicUsize::new(0);
/// When the last datagram from another computer came, by `GetTickCount64`. Then the last one before 15 s
/// or more without any, and the first one after them.
static HEARD: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

fn hear() {
    // SAFETY: a plain clock.
    let now = unsafe { GetTickCount64() };
    let last = HEARD[0].swap(now, Relaxed);
    if last != 0 && now - last >= 15_000 {
        HEARD[1].store(last, Relaxed);
        HEARD[2].store(now, Relaxed);
    }
}

/// How long ago the last one came, if any ever did. Roblox's side of Team Create sends some thirty a
/// second. The first ones after a long silence may only say that the session is over, so for 10 s they
/// don't count in the first number.
pub fn heard() -> Option<[Duration; 2]> {
    let [last, before, after] = [0, 1, 2].map(|i| HEARD[i].load(Relaxed));
    // SAFETY: a plain clock.
    let now = unsafe { GetTickCount64() };
    let at = match now.saturating_sub(after) {
        ..10_000 if after != 0 => before,
        _ => last,
    };
    (at != 0).then(|| [at, last].map(|at| Duration::from_millis(now.saturating_sub(at))))
}

/// `hook(symbol, ours, genuine)` puts a function of ours in front of one that Studio imports.
pub fn install(hook: impl Fn(&str, usize, &AtomicUsize)) {
    if Speed::Loopback.on() {
        hook("sendto", send_to as *const () as usize, &SEND_TO);
        hook("WSASendMsg", send_msg as *const () as usize, &SEND_MSG);
        hook("connect", connect as *const () as usize, &CONNECT);
        hook("WSARecvFrom", recv_from as *const () as usize, &RECV_FROM);
    }
    if Speed::WebWait.on() {
        delivery::install(&hook);
        hook(
            "WSAEventSelect",
            watch_web as *const () as usize,
            &EVENT_SELECT,
        );
    }
    if Speed::Loopback.on() || Speed::WebWait.on() {
        hook("closesocket", close as *const () as usize, &CLOSE);
    }
}

fn ports() -> MutexGuard<'static, Vec<Port>> {
    PORTS.lock().unwrap_or_else(|e| e.into_inner())
}

fn loop_of(wake: SOCKET) -> Option<&'static Loop> {
    let loops = LOOPS.lock().unwrap_or_else(|e| e.into_inner());
    loops.iter().copied().find(|l| l.wake.load(Relaxed) == wake)
}

type Name = unsafe extern "system" fn(SOCKET, *mut SOCKADDR, *mut i32) -> i32;

fn to(ip: u32, port: u16) -> SOCKADDR_IN {
    // SAFETY: plain numbers.
    let mut a: SOCKADDR_IN = unsafe { std::mem::zeroed() };
    a.sin_family = AF_INET;
    a.sin_port = port;
    a.sin_addr.S_un.S_addr = ip;
    a
}

/// Where `socket` is bound, or what it is connected to.
fn name(socket: SOCKET, which: Name) -> Option<Address> {
    // SAFETY: room for the address of any family, of which `len` says how much was written.
    unsafe {
        let mut at: SOCKADDR_STORAGE = std::mem::zeroed();
        let mut len = size_of_val(&at) as i32;
        let got = which(socket, (&raw mut at).cast(), &mut len);
        (got == 0).then(|| address((&raw const at).cast(), len))?
    }
}

/// The address and port at `at` as they lie there, if they are IPv4 and there is a port.
///
/// # Safety
/// `len` bytes of an address, or null.
unsafe fn address(at: *const SOCKADDR, len: i32) -> Option<Address> {
    if at.is_null() || len < size_of::<SOCKADDR_IN>() as i32 {
        return None;
    }
    // SAFETY: caller contract.
    let at = unsafe { at.cast::<SOCKADDR_IN>().read_unaligned() };
    let ip = unsafe { at.sin_addr.S_un.S_addr };
    (at.sin_family == AF_INET && at.sin_port != 0).then_some((ip, at.sin_port))
}

/// On a bound socket an empty read gets WSAEWOULDBLOCK. Before connect binds the
/// client it gets WSAEINVAL and Studio stops listening. For an unknown address,
/// check for a read event on this socket, leaving the shared event alone.
fn may_read(socket: SOCKET, at: Option<Address>) -> bool {
    if at.is_some() {
        return true;
    }
    let mut events = WSANETWORKEVENTS::default();
    // SAFETY: a watched socket.
    unsafe {
        WSAEnumNetworkEvents(socket, 0, &mut events) == 0
            && events.lNetworkEvents & FD_READ as i32 != 0
    }
}

impl Loop {
    /// Something is there for the loop.
    fn rouse(&self) {
        match self.state.load(SeqCst) {
            // SAFETY: an event of ours, which stays.
            WAITS => unsafe {
                SetEvent(self.events[0] as HANDLE);
            },
            SELECTS => unsafe {
                // SAFETY: the loop's own socket and address. One that is closed takes nothing.
                let genuine: SendTo = std::mem::transmute(SEND_TO.load(Acquire));
                let to = to(LOCALHOST, self.port.load(Relaxed));
                let len = size_of_val(&to) as i32;
                let wake = self.wake.load(Relaxed);
                genuine(
                    wake,
                    [0u8; WAKE as usize].as_ptr(),
                    WAKE,
                    0,
                    (&raw const to).cast(),
                    len,
                );
            },
            _ => {}
        }
    }

    /// Winsock may have something for each of its sockets.
    fn look_outside(&'static self, ports: &mut [Port]) {
        for p in ports.iter_mut().filter(|p| std::ptr::eq(p.of, self)) {
            p.outside |= may_read(p.socket, p.at);
        }
    }

    /// Know `socket`, and have Winsock tell of what comes for it. No for one that is no UDP socket.
    fn watch(&'static self, socket: SOCKET, ports: &mut Vec<Port>) -> bool {
        if let Some(p) = ports
            .iter_mut()
            .find(|p| p.socket == socket && std::ptr::eq(p.of, self))
        {
            p.at = p.at.or_else(|| name(socket, getsockname));
            return true;
        }
        let ask = |what| {
            let (mut value, mut len) = (0i32, 4);
            // SAFETY: four bytes for a number.
            let got =
                unsafe { getsockopt(socket, SOL_SOCKET, what, (&raw mut value).cast(), &mut len) };
            (got == 0).then_some(value)
        };
        // SAFETY: a socket of the loop, which never blocks, and an event that stays.
        if ask(SO_TYPE) != Some(SOCK_DGRAM)
            || unsafe { WSAEventSelect(socket, self.events[1] as _, FD_READ as i32) } != 0
        {
            return false;
        }
        // Another loop had it.
        ports.retain(|p| p.socket != socket);
        let at = name(socket, getsockname);
        ports.push(Port {
            socket,
            of: self,
            at,
            peer: name(socket, getpeername),
            queue: VecDeque::new(),
            inbox: VecDeque::new(),
            socket_first: false,
            held: 0,
            room: (ask(SO_RCVBUF).unwrap_or(0) as usize).max(LARGEST),
            outside: may_read(socket, at),
            came: [0; 2],
        });
        true
    }
}

thread_local! {
    /// When a loop's thread last looked for datagrams from outside.
    static LOOKED: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// The sockets in `set`.
///
/// # Safety
/// Null, or a set of the length it says. Studio's go beyond 64.
unsafe fn sockets<'a>(set: *mut FD_SET) -> &'a mut [SOCKET] {
    if set.is_null() {
        return &mut [];
    }
    // SAFETY: caller contract.
    unsafe {
        std::slice::from_raw_parts_mut((&raw mut (*set).fd_array).cast(), (*set).fd_count as usize)
    }
}

/// Stand in for `select` if one of the loops calls it. A wake-up ends it as a timeout does: the
/// engine has no use for the datagram.
///
/// # Safety
/// `select`'s own arguments, and `genuine` is that function.
pub unsafe fn select(
    read: *mut FD_SET,
    write: *mut FD_SET,
    except: *mut FD_SET,
    timeout: *const TIMEVAL,
    genuine: Select,
    wait: Wait,
) -> Option<i32> {
    if WEB.get() {
        // SAFETY: caller contract.
        return unsafe { delivery::select(read, write, except, timeout, genuine) };
    }
    // SAFETY: caller contract.
    let (wanted, writes) = unsafe { (sockets(read), sockets(write)) };
    let me = loop_of(*wanted.first()?)?;
    let known = {
        let mut ports = ports();
        wanted[1..].iter().all(|&s| me.watch(s, &mut ports))
    };
    // SAFETY: caller contract.
    unsafe {
        if !known || !writes.is_empty() {
            return Some(me.select(read, write, except, timeout, genuine));
        }
        let end = (!timeout.is_null()).then(|| {
            let t = &*timeout;
            Instant::now()
                + Duration::from_secs(t.tv_sec.max(0) as u64)
                + Duration::from_micros(t.tv_usec.max(0) as u64)
        });
        let ready = me.wait(wanted, end, wait);
        (*read).fd_count = ready as u32;
        if !except.is_null() {
            (*except).fd_count = 0;
        }
        Some(ready as i32)
    }
}

/// Arm the wake event or return delivery to Winsock. A datagram published
/// before that must be read here instead of going to sleep.
fn before_wait(wanted: &[SOCKET], arm: fn(&relay::Inbox) -> bool) -> bool {
    ports()
        .iter()
        .any(|p| wanted.contains(&p.socket) && (!p.queue.is_empty() || p.inbox.iter().any(arm)))
}

impl Port {
    fn queued(&self) -> bool {
        !self.queue.is_empty() || self.inbox.iter().any(relay::Inbox::pending)
    }
}

impl Loop {
    /// Wait until something came for one of `wanted[1..]`, the loop is woken or `end` is there. Those
    /// with something then come first in `wanted`, as many as it returns.
    fn wait(&'static self, wanted: &mut [SOCKET], end: Option<Instant>, wait: Wait) -> usize {
        // `meet` left it in Winsock's `select`.
        self.state.store(AWAY, SeqCst);
        let now = Instant::now();
        if LOOKED.get().is_none_or(|t| now - t >= LOOK) {
            LOOKED.set(Some(now));
            // SAFETY: an event of ours.
            if unsafe { WaitForSingleObject(self.events[1] as HANDLE, 0) } == WAIT_OBJECT_0 {
                self.look_outside(&mut ports());
            }
        }
        loop {
            let woken = self.woken.swap(false, SeqCst);
            let mut ready = 0;
            {
                let ports = ports();
                for i in 1..wanted.len() {
                    let p = ports.iter().find(|p| p.socket == wanted[i]);
                    if p.is_some_and(|p| p.outside || p.queued()) {
                        wanted[ready] = wanted[i];
                        ready += 1;
                    }
                }
            }
            let left = end.map(|end| end.saturating_duration_since(Instant::now()));
            if woken || ready > 0 || left == Some(Duration::ZERO) {
                return ready;
            }
            // Not before it is due.
            let left = left.map_or(u32::MAX, |d| {
                d.as_micros().div_ceil(1000).min(u32::MAX as u128 - 1) as u32
            });
            self.state.store(WAITS, SeqCst);
            // Whoever put something there before that did not set the event.
            let there = self.woken.load(SeqCst) || before_wait(&wanted[1..], relay::Inbox::sleep);
            // SAFETY: events of ours.
            let r = if there {
                WAIT_OBJECT_0
            } else {
                unsafe { wait(&self.events.map(|e| e as HANDLE), left) }
            };
            self.state.store(AWAY, SeqCst);
            if r == WAIT_OBJECT_0 + 1 {
                self.look_outside(&mut ports());
            } else if r != WAIT_OBJECT_0 && r != WAIT_TIMEOUT {
                return 0;
            }
        }
    }

    /// Winsock's `select`, for a loop that waits until it can write or has other sockets than UDP.
    ///
    /// # Safety
    /// As `select`.
    unsafe fn select(
        &'static self,
        read: *mut FD_SET,
        write: *mut FD_SET,
        except: *mut FD_SET,
        timeout: *const TIMEVAL,
        genuine: Select,
    ) -> i32 {
        // SAFETY: caller contract; `read` still has the room for all that it named.
        unsafe {
            let wanted = sockets(read)[1..].to_vec();
            self.state.store(SELECTS, SeqCst);
            let there = self.woken.swap(false, SeqCst) || before_wait(&wanted, relay::Inbox::pause);
            let at_once = TIMEVAL {
                tv_sec: 0,
                tv_usec: 0,
            };
            let timeout = if there { &raw const at_once } else { timeout };
            let mut ready = genuine(0, read, write, except, timeout);
            self.state.store(AWAY, SeqCst);
            if ready < 0 {
                return ready;
            }
            let mut ports = ports();
            for p in ports.iter_mut().filter(|p| wanted.contains(&p.socket)) {
                let here = sockets(read).contains(&p.socket);
                p.outside |= here;
                if !here && p.queued() {
                    let set = &mut *read;
                    let end = (&raw mut set.fd_array)
                        .cast::<SOCKET>()
                        .add(set.fd_count as usize);
                    end.write(p.socket);
                    set.fd_count += 1;
                    ready += 1;
                }
            }
            ready
        }
    }
}

type SendTo = unsafe extern "system" fn(SOCKET, *const u8, i32, i32, *const SOCKADDR, i32) -> i32;

unsafe extern "system" fn send_to(
    socket: SOCKET,
    data: *const u8,
    len: i32,
    flags: i32,
    to: *const SOCKADDR,
    to_len: i32,
) -> i32 {
    if len == WAKE
        && let Some(l) = loop_of(socket)
    {
        l.woken.store(true, SeqCst);
        l.rouse();
        return len;
    }
    // SAFETY: the caller's own arguments.
    unsafe {
        let genuine: SendTo = std::mem::transmute(SEND_TO.load(Acquire));
        let sent = genuine(socket, data, len, flags, to, to_len);
        // The first time a loop wakes itself shows that it is one.
        if len == WAKE
            && sent == len
            && let Some((LOCALHOST, port)) = address(to, to_len)
            && name(socket, getsockname) == Some((LOCALHOST, port))
        {
            meet(socket, port);
        }
        sent
    }
}

/// `wake` is what a loop wakes itself with. It is in Winsock's `select` now, or about to look at its
/// flag.
fn meet(wake: SOCKET, port: u16) {
    let mut loops = LOOPS.lock().unwrap_or_else(|e| e.into_inner());
    let free = loops
        .iter()
        .copied()
        .find(|l| l.wake.load(Relaxed) == INVALID_SOCKET);
    let l = free.unwrap_or_else(|| {
        // SAFETY: plain events that reset themselves.
        let event = || unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) } as usize;
        let l: &'static Loop = Box::leak(Box::new(Loop {
            wake: AtomicUsize::new(INVALID_SOCKET),
            port: AtomicU16::new(0),
            state: AtomicU8::new(AWAY),
            woken: AtomicBool::new(false),
            events: [event(), event()],
        }));
        loops.push(l);
        l
    });
    l.port.store(port, Relaxed);
    l.woken.store(false, Relaxed);
    // Until its next `select` it may sit in one that began before it was known.
    l.state.store(SELECTS, SeqCst);
    l.wake.store(wake, Release);
}

type SendMsg = unsafe extern "system" fn(
    SOCKET,
    *const WSAMSG,
    u32,
    *mut u32,
    *mut c_void,
    *const c_void,
) -> i32;

unsafe extern "system" fn send_msg(
    socket: SOCKET,
    msg: *const WSAMSG,
    flags: u32,
    sent: *mut u32,
    overlapped: *mut c_void,
    done: *const c_void,
) -> i32 {
    // SAFETY: the caller's own arguments.
    unsafe {
        if flags == 0
            && overlapped.is_null()
            && !sent.is_null()
            && let Some(n) = keep(socket, &*msg)
        {
            *sent = n as u32;
            return 0;
        }
        let genuine: SendMsg = std::mem::transmute(SEND_MSG.load(Acquire));
        genuine(socket, msg, flags, sent, overlapped, done)
    }
}

/// Queue one datagram for this process or a local test player, returning its length.
/// Like the system's own it is gone when the socket here has no room.
///
/// # Safety
/// A message as `WSASendMsg` takes it.
unsafe fn keep(socket: SOCKET, msg: &WSAMSG) -> Option<usize> {
    // SAFETY: caller contract.
    let (to, parts, source) = unsafe {
        let to = address(msg.name, msg.namelen);
        let parts = std::slice::from_raw_parts(msg.lpBuffers, msg.dwBufferCount as usize);
        (to, parts, source(&msg.Control)?)
    };
    let len = parts.iter().map(|b| b.len as usize).sum::<usize>();
    if len > LARGEST {
        return None;
    }
    if source.is_some_and(|ip| ip != LOCALHOST) {
        return None;
    }
    let mut ports = ports();
    let from = ports.iter().find(|p| p.socket == socket)?;
    let to = if msg.name.is_null() { from.peer } else { to }.filter(|to| to.0 == LOCALHOST)?;
    let from = from.at.filter(|at| [0, LOCALHOST].contains(&at.0))?;
    let from = (LOCALHOST, from.1);
    let Some(p) = ports.iter_mut().find(|p| {
        p.at.is_some_and(|at| at.1 == to.1 && [0, to.0].contains(&at.0))
    }) else {
        // SAFETY: caller contract.
        return unsafe { relay::send(from.1, to.1, parts, len) };
    };
    if p.peer.is_some_and(|peer| peer != from) {
        return None;
    }
    if p.held + len <= p.room {
        let mut data = Vec::with_capacity(len);
        for b in parts {
            // SAFETY: caller contract.
            data.extend_from_slice(unsafe { std::slice::from_raw_parts(b.buf, b.len as usize) });
        }
        p.queue.push_back((from, data.into()));
        p.held += len;
        p.came[0] += 1;
    }
    let of = p.of;
    drop(ports);
    of.rouse();
    Some(len)
}

/// The address that a message's control data sends it from, if they name one. None for any other
/// control data.
///
/// # Safety
/// Control data as `WSASendMsg` takes them.
unsafe fn source(control: &WSABUF) -> Option<Option<u32>> {
    let head = size_of::<CMSGHDR>();
    if control.len == 0 || control.buf.is_null() {
        return Some(None);
    }
    if (control.len as usize) < head + size_of::<IN_PKTINFO>() {
        return None;
    }
    // SAFETY: caller contract, and there is that much.
    unsafe {
        let at = control.buf.cast::<CMSGHDR>().read_unaligned();
        let last = at.cmsg_len.next_multiple_of(8) >= control.len as usize;
        if !last || (at.cmsg_level, at.cmsg_type) != (IPPROTO_IP, IP_PKTINFO) {
            return None;
        }
        let info = control.buf.add(head).cast::<IN_PKTINFO>().read_unaligned();
        let ip = info.ipi_addr.S_un.S_addr;
        Some((ip != 0).then_some(ip))
    }
}

type RecvFrom = unsafe extern "system" fn(
    SOCKET,
    *const WSABUF,
    u32,
    *mut u32,
    *mut u32,
    *mut SOCKADDR,
    *mut i32,
    *mut c_void,
    *const c_void,
) -> i32;

unsafe extern "system" fn recv_from(
    socket: SOCKET,
    parts: *const WSABUF,
    count: u32,
    got: *mut u32,
    flags: *mut u32,
    from: *mut SOCKADDR,
    from_len: *mut i32,
    overlapped: *mut c_void,
    done: *const c_void,
) -> i32 {
    // SAFETY: the caller's own arguments.
    unsafe {
        let ours = overlapped.is_null() && !got.is_null() && !flags.is_null() && *flags == 0;
        let deliver = |at, data: &[u8]| {
            let parts = std::slice::from_raw_parts(parts, count as usize);
            hand_out(data, at, parts, got, from, from_len)
        };
        let player = |p: &mut Port, i: usize| {
            // The server hears all players on one socket. Give each a turn.
            let r = p.inbox[i].pop(deliver);
            p.inbox.rotate_left(i + 1);
            p.socket_first = p.outside;
            p.came[1] += u64::from(r == 0);
            r
        };
        let mut pending = None;
        if ours && let Some(p) = ports().iter_mut().find(|p| p.socket == socket) {
            if let Some((at, data)) = p.queue.pop_front() {
                p.held -= data.len();
                return deliver(at, &data);
            }
            if let Some(i) = p.inbox.iter().position(relay::Inbox::pending) {
                let checking = p.inbox[i].check_socket(p.came[1]);
                if !(checking || p.socket_first && p.outside) {
                    return player(p, i);
                }
                // A fallback on this socket can belong to any player.
                if let Some(j) = p.inbox.iter().position(relay::Inbox::before_fallback) {
                    return player(p, j);
                }
                pending = Some(p.inbox[i].src);
                if checking {
                    p.inbox.rotate_left(i + 1);
                }
            } else if !p.outside {
                WSASetLastError(WSAEWOULDBLOCK);
                return SOCKET_ERROR;
            }
            // For what comes after this Winsock sets the event. The loop can hear that before this
            // thread is back here, and nobody tells it twice.
            p.outside = false;
            p.socket_first = false;
        }
        let genuine: RecvFrom = std::mem::transmute(RECV_FROM.load(Acquire));
        let r = genuine(
            socket, parts, count, got, flags, from, from_len, overlapped, done,
        );
        if ours {
            let error = if r == 0 { 0 } else { WSAGetLastError() };
            if r == 0
                && !from.is_null()
                && !from_len.is_null()
                && address(from, *from_len).is_none_or(|(ip, _)| ip.to_ne_bytes()[0] != 127)
            {
                hear();
            }
            if let Some(p) = ports().iter_mut().find(|p| p.socket == socket) {
                p.outside |= error != WSAEWOULDBLOCK;
                // This empty read only covers packets published before it began.
                if error == WSAEWOULDBLOCK
                    && let Some(src) = pending
                    && let Some(i) = p.inbox.iter().position(|rx| rx.src == src && rx.pending())
                {
                    return player(p, i);
                }
                p.came[1] += u64::from(r == 0);
                if r == 0
                    && !from.is_null()
                    && !from_len.is_null()
                    && let Some(src) = address(from, *from_len)
                {
                    relay::open(p, src);
                }
            }
            if r != 0 {
                WSASetLastError(error);
            }
        }
        r
    }
}

/// Give a datagram out as `WSARecvFrom` does. What the buffers have no room for is lost.
///
/// # Safety
/// The caller's arguments of `WSARecvFrom`.
unsafe fn hand_out(
    data: &[u8],
    at: Address,
    parts: &[WSABUF],
    got: *mut u32,
    from: *mut SOCKADDR,
    from_len: *mut i32,
) -> i32 {
    let mut rest = data;
    // SAFETY: caller contract.
    unsafe {
        for b in parts {
            let n = rest.len().min(b.len as usize);
            b.buf.copy_from_nonoverlapping(rest.as_ptr(), n);
            rest = &rest[n..];
        }
        *got = (data.len() - rest.len()) as u32;
        let len = size_of::<SOCKADDR_IN>() as i32;
        if !from.is_null() && !from_len.is_null() && *from_len >= len {
            from.cast::<SOCKADDR_IN>().write_unaligned(to(at.0, at.1));
            *from_len = len;
        }
        if rest.is_empty() {
            return 0;
        }
        WSASetLastError(WSAEMSGSIZE);
        SOCKET_ERROR
    }
}

unsafe extern "system" fn connect(socket: SOCKET, to: *const SOCKADDR, len: i32) -> i32 {
    // SAFETY: the caller's own arguments.
    unsafe {
        let genuine: unsafe extern "system" fn(SOCKET, *const SOCKADDR, i32) -> i32 =
            std::mem::transmute(CONNECT.load(Acquire));
        let r = genuine(socket, to, len);
        if let Some(p) = ports().iter_mut().find(|p| p.socket == socket) {
            p.peer = name(socket, getpeername);
            p.at = name(socket, getsockname);
            p.inbox.retain(|rx| rx.matches(p.at, p.peer));
        }
        r
    }
}

unsafe extern "system" fn close(socket: SOCKET) -> i32 {
    // Its number may be another socket's as soon as it is closed.
    let mut ports = ports();
    if let Some(i) = ports.iter().position(|p| p.socket == socket) {
        let [here, outside] = ports.swap_remove(i).came;
        line(format_args!(
            "loopback: {here} datagrams stayed here, {outside} came from outside"
        ));
    }
    drop(ports);
    if let Some(l) = loop_of(socket) {
        l.wake.store(INVALID_SOCKET, Relaxed);
    }
    delivery::forget(socket);
    // SAFETY: the caller's own argument.
    unsafe {
        let genuine: unsafe extern "system" fn(SOCKET) -> i32 =
            std::mem::transmute(CLOSE.load(Acquire));
        genuine(socket)
    }
}

/// The sockets of web requests that Winsock watches: the event it sets, and for what.
///
/// Before each wait curl tells Winsock to watch its sockets, and behind it no longer to. That was
/// four of seven requests a look. It stays watched here until curl wants something else of it or
/// closes it. Nothing is missed: curl looks at each socket itself before it waits.
static WATCHED: Mutex<Vec<(SOCKET, usize, i32)>> = Mutex::new(Vec::new());

fn watched() -> MutexGuard<'static, Vec<(SOCKET, usize, i32)>> {
    WATCHED.lock().unwrap_or_else(|e| e.into_inner())
}

thread_local! {
    static WEB: Cell<bool> = const { Cell::new(false) };
}

/// This thread is the one that looks after web requests.
pub fn web_thread() {
    WEB.set(true);
}

unsafe extern "system" fn watch_web(socket: SOCKET, event: WSAEVENT, news: i32) -> i32 {
    if WEB.get() && news & FD_READ as i32 != 0 {
        delivery::waits_for(socket);
    }
    let socket = active(socket);
    // SAFETY: the caller's own arguments.
    let genuine = || unsafe {
        let genuine: unsafe extern "system" fn(SOCKET, WSAEVENT, i32) -> i32 =
            std::mem::transmute(EVENT_SELECT.load(Acquire));
        genuine(socket, event, news)
    };
    if !WEB.get() {
        return genuine();
    }
    let mut watched = watched();
    if let Some(i) = watched.iter().position(|w| w.0 == socket) {
        let (_, set, wanted) = watched[i];
        if set == event as usize && [0, wanted].contains(&news) {
            return 0;
        }
        watched.swap_remove(i);
    }
    let r = genuine();
    if r == 0 && news != 0 {
        watched.push((socket, event as usize, news));
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::UdpSocket;
    use std::os::windows::io::{AsRawSocket, FromRawSocket, IntoRawSocket};
    use std::thread;
    use windows_sys::Win32::System::Threading::WaitForMultipleObjects;

    thread_local! {
        /// How often this thread's loop went to sleep.
        static WAITS: Cell<u32> = const { Cell::new(0) };
    }

    /// The engine's loop: a socket to wake it with, and those it reads.
    struct Poller {
        wake: UdpSocket,
        reads: Vec<UdpSocket>,
    }

    impl Poller {
        /// With `n` sockets, awake for the first time.
        fn new(n: usize) -> Self {
            SEND_TO.store(sendto as *const () as usize, Release);
            SEND_MSG.store(WSASendMsg as *const () as usize, Release);
            RECV_FROM.store(WSARecvFrom as *const () as usize, Release);
            CLOSE.store(closesocket as *const () as usize, Release);
            let new = || {
                let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
                socket.set_nonblocking(true).unwrap();
                socket
            };
            let poller = Self {
                wake: new(),
                reads: (0..n).map(|_| new()).collect(),
            };
            // Nobody knew it for a loop before this one.
            poller.wake();
            poller.wake.set_nonblocking(false).unwrap();
            assert_eq!(poller.wake.recv(&mut [0; 99]).unwrap(), 16);
            poller
        }

        fn wake(&self) {
            let (ip, port) = name(self.wake.as_raw_socket() as SOCKET, getsockname).unwrap();
            let to = to(ip, port);
            // SAFETY: 16 bytes and an address.
            let sent = unsafe {
                send_to(
                    self.wake.as_raw_socket() as SOCKET,
                    [0; 16].as_ptr(),
                    16,
                    0,
                    (&raw const to).cast(),
                    16,
                )
            };
            assert_eq!(sent, 16);
        }

        /// Which of its sockets have something, and how many `select` counts.
        fn select(&self, ms: i32) -> (Vec<usize>, i32) {
            self.select_with(ms, false)
        }

        fn select_with(&self, ms: i32, writes: bool) -> (Vec<usize>, i32) {
            // SAFETY: sets with room for all, and Winsock's own function.
            unsafe {
                let mut read: FD_SET = std::mem::zeroed();
                let all = std::iter::once(&self.wake).chain(&self.reads);
                for (i, s) in all.enumerate() {
                    read.fd_array[i] = s.as_raw_socket() as SOCKET;
                    read.fd_count += 1;
                }
                let (mut write, mut except) = (read, read);
                write.fd_count = 0;
                if writes {
                    write.fd_array[0] = read.fd_array[1];
                    write.fd_count = 1;
                }
                let timeout = TIMEVAL {
                    tv_sec: ms / 1000,
                    tv_usec: ms % 1000 * 1000,
                };
                let n = select(
                    &mut read,
                    &mut write,
                    &mut except,
                    &timeout,
                    windows_sys::Win32::Networking::WinSock::select,
                    |events, ms| {
                        WAITS.set(WAITS.get() + 1);
                        WaitForMultipleObjects(events.len() as u32, events.as_ptr(), 0, ms)
                    },
                )
                .expect("the loop is known");
                let ready = sockets(&mut read);
                let which = |s: &UdpSocket| ready.contains(&(s.as_raw_socket() as SOCKET));
                (
                    (0..self.reads.len())
                        .filter(|&i| which(&self.reads[i]))
                        .collect(),
                    n,
                )
            }
        }

        fn close(self) {
            for s in self.reads.into_iter().chain([self.wake]) {
                // SAFETY: a socket that nobody uses after this.
                assert_eq!(unsafe { close(s.into_raw_socket() as SOCKET) }, 0);
            }
        }
    }

    fn send(from: &UdpSocket, at: &UdpSocket, data: &[u8]) {
        let (_, port) = name(at.as_raw_socket() as SOCKET, getsockname).unwrap();
        send_msg_to(from, Some(to(LOCALHOST, port)), data);
    }

    fn send_to_partner(from: &UdpSocket, data: &[u8]) {
        send_msg_to(from, None, data);
    }

    fn send_msg_to(from: &UdpSocket, mut to: Option<SOCKADDR_IN>, data: &[u8]) {
        let mut sent = 0;
        let (head, tail) = data.split_at(data.len() / 2);
        let mut parts = [head, tail].map(|b| WSABUF {
            len: b.len() as u32,
            buf: b.as_ptr().cast_mut(),
        });
        let msg = WSAMSG {
            name: to
                .as_mut()
                .map_or(std::ptr::null_mut(), |to| (&raw mut *to).cast()),
            namelen: to.map_or(0, |_| 16),
            lpBuffers: parts.as_mut_ptr(),
            dwBufferCount: 2,
            Control: WSABUF {
                len: 0,
                buf: std::ptr::null_mut(),
            },
            dwFlags: 0,
        };
        // SAFETY: a message as Winsock takes it.
        let r = unsafe {
            send_msg(
                from.as_raw_socket() as SOCKET,
                &msg,
                0,
                &mut sent,
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        assert_eq!((r, sent as usize), (0, data.len()));
    }

    /// The next datagram, up to `room` bytes, and the port it is from, or Winsock's error.
    fn receive(at: &UdpSocket, room: usize) -> Result<(Vec<u8>, u16), i32> {
        let mut data = vec![0; room];
        let part = WSABUF {
            len: room as u32,
            buf: data.as_mut_ptr(),
        };
        let (mut got, mut flags, mut len) = (0, 0, 128);
        // SAFETY: room for the data and any address.
        unsafe {
            let mut from: SOCKADDR_STORAGE = std::mem::zeroed();
            let from = (&raw mut from).cast::<SOCKADDR>();
            let s = at.as_raw_socket() as SOCKET;
            let no = std::ptr::null_mut();
            if recv_from(s, &part, 1, &mut got, &mut flags, from, &mut len, no, no) != 0 {
                return Err(WSAGetLastError());
            }
            data.truncate(got as usize);
            Ok((data, u16::from_be(address(from, len).unwrap().1)))
        }
    }

    fn port(s: &UdpSocket) -> u16 {
        s.local_addr().unwrap().port()
    }

    /// Nothing is left of what came from outside.
    fn settle(p: &Poller) {
        loop {
            let (ready, n) = p.select(0);
            assert_eq!(ready.len(), n as usize);
            if n == 0 {
                return;
            }
            for i in ready {
                assert_eq!(receive(&p.reads[i], 9), Err(WSAEWOULDBLOCK));
            }
        }
    }

    #[test]
    fn a_wake_up_ends_the_wait_and_only_one() {
        let p = Poller::new(1);
        settle(&p);
        let start = Instant::now();
        thread::scope(|s| {
            s.spawn(|| {
                thread::sleep(Duration::from_millis(50));
                p.wake();
            });
            assert_eq!(p.select(10_000), (vec![], 0));
        });
        assert!(start.elapsed() < Duration::from_secs(5));
        // One that comes while the loop is at work ends its next wait.
        p.wake();
        let start = Instant::now();
        assert_eq!(p.select(10_000), (vec![], 0));
        assert!(start.elapsed() < Duration::from_secs(5));
        let start = Instant::now();
        assert_eq!(p.select(60), (vec![], 0));
        assert!(start.elapsed() >= Duration::from_millis(60));
        p.close();
    }

    #[test]
    fn datagrams_stay_here_in_order() {
        let p = Poller::new(3);
        settle(&p);
        let [a, b, c] = &p.reads[..] else {
            unreachable!()
        };
        send(a, b, b"one");
        send(c, b, b"");
        send(a, b, b"three");
        // Winsock has none of them.
        assert_eq!(
            b.recv(&mut [0; 9]).unwrap_err().raw_os_error(),
            Some(WSAEWOULDBLOCK)
        );
        assert_eq!(p.select(10_000), (vec![1], 1));
        assert_eq!(receive(b, 9), Ok((b"one".to_vec(), port(a))));
        assert_eq!(p.select(10_000), (vec![1], 1));
        assert_eq!(receive(b, 9), Ok((vec![], port(c))));
        assert_eq!(receive(b, 4), Err(WSAEMSGSIZE));
        assert_eq!(receive(b, 9), Err(WSAEWOULDBLOCK));
        assert_eq!(p.select(0), (vec![], 0));
        thread::scope(|s| {
            s.spawn(|| {
                thread::sleep(Duration::from_millis(50));
                send(b, a, b"four");
            });
            assert_eq!(p.select(10_000), (vec![0], 1));
        });
        assert_eq!(receive(a, 9), Ok((b"four".to_vec(), port(b))));
        p.close();
    }

    #[test]
    fn a_datagram_that_nobody_reads_lets_the_loop_sleep() {
        let mut p = Poller::new(3);
        settle(&p);
        send(&p.reads[0], &p.reads[2], b"left");
        let unread = p.reads.pop().unwrap();
        WAITS.set(0);
        let start = Instant::now();
        assert_eq!(p.select(60), (vec![], 0));
        assert!(start.elapsed() >= Duration::from_millis(60));
        assert!((1..9).contains(&WAITS.get()), "{}", WAITS.get());
        // With a socket of another kind it waits in Winsock.
        let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        // SAFETY: nobody else has the socket.
        p.reads
            .push(unsafe { UdpSocket::from_raw_socket(tcp.into_raw_socket()) });
        let start = Instant::now();
        assert_eq!(p.select(60), (vec![], 0));
        assert!(start.elapsed() >= Duration::from_millis(50));
        // It is still there for who reads it again.
        p.reads.push(unread);
        assert_eq!(p.select(10_000), (vec![3], 1));
        assert_eq!(receive(&p.reads[3], 9).unwrap().0, b"left");
        p.close();
    }

    #[test]
    fn no_datagram_is_lost_when_another_thread_reads() {
        let p = Poller::new(1);
        settle(&p);
        let other = UdpSocket::bind("127.0.0.1:0").unwrap();
        let to = p.reads[0].local_addr().unwrap();
        let [ready, got, over] = [const { AtomicUsize::new(0) }; 3];
        thread::scope(|s| {
            s.spawn(|| {
                while over.load(SeqCst) == 0 {
                    if !p.select(100).0.is_empty() {
                        ready.store(1, SeqCst);
                    }
                }
            });
            s.spawn(|| {
                while over.load(SeqCst) == 0 {
                    if ready.swap(0, SeqCst) == 0 {
                        thread::yield_now();
                        continue;
                    }
                    while receive(&p.reads[0], 9).is_ok() {
                        got.fetch_add(1, SeqCst);
                    }
                }
            });
            let mut n = 0;
            while n < 5000 {
                other.send_to(b"news", to).unwrap();
                let at = Instant::now();
                while got.load(SeqCst) == n && at.elapsed() < Duration::from_secs(3) {
                    thread::yield_now();
                }
                if got.load(SeqCst) == n {
                    break;
                }
                n += 1;
            }
            over.store(1, SeqCst);
            assert_eq!(n, 5000);
        });
        p.close();
    }

    #[test]
    fn an_unbound_socket_is_never_readable() {
        let mut p = Poller::new(1);
        settle(&p);
        // SAFETY: a new UDP socket, owned by the poller.
        let s = unsafe { socket(AF_INET as i32, SOCK_DGRAM, IPPROTO_UDP) };
        assert_ne!(s, INVALID_SOCKET);
        p.reads.push(unsafe { UdpSocket::from_raw_socket(s as _) });
        assert_eq!(p.select(0), (vec![], 0));
        let to = p.reads[0].local_addr().unwrap();
        p.wake.send_to(b"hi", to).unwrap();
        assert_eq!(p.select(10_000), (vec![0], 1));
        p.close();
    }

    #[test]
    fn a_connected_socket_has_one_partner() {
        let p = Poller::new(3);
        let [a, b, c] = &p.reads[..] else {
            unreachable!()
        };
        a.connect(b.local_addr().unwrap()).unwrap();
        settle(&p);
        let came = |s: &UdpSocket| {
            let s = s.as_raw_socket() as SOCKET;
            ports().iter().find(|p| p.socket == s).unwrap().came
        };
        send_to_partner(a, b"to b");
        assert_eq!(p.select(10_000), (vec![1], 1));
        assert_eq!(receive(b, 9), Ok((b"to b".to_vec(), port(a))));
        send(b, a, b"back");
        assert_eq!(p.select(10_000), (vec![0], 1));
        assert_eq!(receive(a, 9), Ok((b"back".to_vec(), port(b))));
        assert_eq!((came(a), came(b)), ([1, 0], [1, 0]));
        // The system gives it nothing of anybody else, and neither do we.
        send(c, a, b"lost");
        thread::sleep(Duration::from_millis(30));
        settle(&p);
        // Connected again, while it is known.
        CONNECT.store(
            windows_sys::Win32::Networking::WinSock::connect as *const () as usize,
            Release,
        );
        let (ip, port_c) = name(c.as_raw_socket() as SOCKET, getsockname).unwrap();
        let to = to(ip, port_c);
        // SAFETY: a socket and an address.
        assert_eq!(
            unsafe { connect(a.as_raw_socket() as SOCKET, (&raw const to).cast(), 16) },
            0
        );
        send_to_partner(a, b"to c");
        assert_eq!(p.select(10_000), (vec![2], 1));
        assert_eq!(receive(c, 9), Ok((b"to c".to_vec(), port(a))));
        p.close();
    }

    #[test]
    fn a_full_queue_drops_like_a_full_socket() {
        let p = Poller::new(2);
        settle(&p);
        let [a, b] = &p.reads[..] else { unreachable!() };
        for i in 0..2000u32 {
            send(a, b, &[&i.to_le_bytes()[..], &[0; 1200]].concat());
        }
        let mut n = 0;
        while let Ok((data, _)) = receive(b, 2000) {
            assert_eq!(data[..4], u32::to_le_bytes(n));
            n += 1;
        }
        assert!((50..2000).contains(&n), "{n}");
        p.close();
    }

    #[test]
    fn a_reused_port_gets_its_first_answer_before_the_watcher_runs() {
        let p = Poller::new(1);
        settle(&p);
        let server = &p.reads[0];
        let next = UdpSocket::bind("127.0.0.1:0").unwrap();
        let src = port(&next).to_be();
        {
            let mut ports = ports();
            let s = ports
                .iter_mut()
                .find(|s| s.socket == server.as_raw_socket() as SOCKET)
                .unwrap();
            relay::exited_after_first_reply(s, src);
            relay::open(s, (LOCALHOST, src));
        }
        send(server, &next, b"reply");
        next.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let mut reply = [0; 5];
        next.recv(&mut reply).unwrap();
        assert_eq!(&reply, b"reply");
        p.close();
    }

    #[test]
    fn others_still_come_through_winsock() {
        let p = Poller::new(2);
        settle(&p);
        let [a, b] = &p.reads[..] else { unreachable!() };
        let other = UdpSocket::bind("127.0.0.1:0").unwrap();
        for round in 0..3 {
            thread::scope(|s| {
                s.spawn(|| {
                    thread::sleep(Duration::from_millis(30));
                    other.send_to(b"hello", a.local_addr().unwrap()).unwrap();
                    other.send_to(b"again", a.local_addr().unwrap()).unwrap();
                });
                assert!(p.select(10_000).0.contains(&0), "{round}");
            });
            for data in [b"hello", b"again"] {
                let start = Instant::now();
                while receive(a, 9) != Ok((data.to_vec(), port(&other))) {
                    assert!(start.elapsed() < Duration::from_secs(5));
                }
            }
            settle(&p);
        }
        // Not even datagrams from here that never end keep them waiting.
        other.send_to(b"hello", b.local_addr().unwrap()).unwrap();
        let start = Instant::now();
        loop {
            send(b, a, b"more");
            let ready = p.select(10_000).0;
            assert!(ready.contains(&0));
            while receive(a, 9).is_ok() {}
            if ready.contains(&1) && receive(b, 9).is_ok() {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
        }
        // And to them.
        send(a, &other, b"answer");
        let mut data = [0; 9];
        assert_eq!(other.recv(&mut data).unwrap(), 6);
        p.close();
    }

    #[test]
    fn a_loop_that_writes_too_waits_in_winsock() {
        let p = Poller::new(2);
        settle(&p);
        let [a, b] = &p.reads[..] else { unreachable!() };
        send(a, b, b"queued");
        // The first can take a datagram, the second has one.
        assert_eq!(p.select_with(10_000, true), (vec![1], 2));
        assert_eq!(receive(b, 9), Ok((b"queued".to_vec(), port(a))));
        p.close();
    }

    #[test]
    fn web_sockets_stay_watched_and_wake_the_wait() {
        EVENT_SELECT.store(WSAEventSelect as *const () as usize, Release);
        CLOSE.store(closesocket as *const () as usize, Release);
        web_thread();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let connect = || std::net::TcpStream::connect(server.local_addr().unwrap()).unwrap();
        let news = (FD_READ | FD_CLOSE) as i32;
        // SAFETY: an event and sockets of this test.
        unsafe {
            let event = WSACreateEvent();
            for round in 0..2 {
                let ours = connect();
                let mut theirs = server.accept().unwrap().0;
                let s = ours.as_raw_socket() as SOCKET;
                // As curl does with each wait.
                let wait = |ms| {
                    assert_eq!(watch_web(s, event, news), 0);
                    let r = WSAWaitForMultipleEvents(1, (&raw const event).cast(), 0, ms, 0);
                    let mut came: WSANETWORKEVENTS = std::mem::zeroed();
                    assert_eq!(WSAEnumNetworkEvents(s, 0, &mut came), 0);
                    assert_eq!(watch_web(s, event, 0), 0);
                    WSAResetEvent(event);
                    (r == 0, came.lNetworkEvents)
                };
                assert_eq!(wait(1), (false, 0), "{round}");
                for _ in 0..2 {
                    thread::scope(|scope| {
                        scope.spawn(|| {
                            thread::sleep(Duration::from_millis(5));
                            std::io::Write::write_all(&mut theirs, b"news").unwrap();
                        });
                        assert_eq!(wait(10_000), (true, FD_READ as i32), "{round}");
                    });
                    let mut data = [0; 9];
                    assert_eq!(recv(s, data.as_mut_ptr(), 9, 0), 4);
                    assert_eq!(wait(1), (false, 0), "{round}");
                }
                assert_eq!(
                    watched().iter().filter(|w| w.1 == event as usize).count(),
                    1
                );
                drop(theirs);
                assert_eq!(wait(10_000), (true, FD_CLOSE as i32), "{round}");
                // The next one often gets the same number.
                assert_eq!(
                    close(std::os::windows::io::IntoRawSocket::into_raw_socket(ours) as SOCKET),
                    0
                );
                assert!(watched().iter().all(|w| w.1 != event as usize));
            }
            WSACloseEvent(event);
        }
    }

    #[test]
    fn closed_sockets_are_forgotten() {
        let p = Poller::new(2);
        settle(&p);
        send(&p.reads[0], &p.reads[1], b"never read");
        let wake = p.wake.as_raw_socket() as SOCKET;
        let kept = || {
            ports()
                .iter()
                .any(|p| p.queue.iter().any(|(_, d)| **d == *b"never read"))
        };
        assert!(loop_of(wake).is_some() && kept());
        p.close();
        assert!(!kept());
    }
}
