//! A headless player and its server on Wine learn each other's ports through
//! Winsock. Then each writes to its own queue and wakes the other's loop.
use super::*;
use crate::patch::source;
use std::cell::UnsafeCell;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicU32, AtomicU64};
use std::sync::{Arc, OnceLock};
use windows_sys::Win32::System::Memory::{FILE_MAP_WRITE, MapViewOfFile};
use windows_sys::Win32::System::Threading::{EVENT_MODIFY_STATE, GetCurrentProcess};

const TAIL: u64 = u32::MAX as u64;
const WIDTH: usize = 1534;

#[repr(C)]
struct Datagram {
    // Number sent over Winsock since the last queued datagram on this route.
    before: u32,
    len: u16,
    data: [u8; WIDTH],
}

#[repr(C)]
struct Ring<Slots: ?Sized = [UnsafeCell<Datagram>]> {
    // The high half holds both ports, or zero when delivery is through Winsock.
    // The low half is the number published. Change them in one operation so
    // publishing cannot race the player's last check before it waits.
    state: AtomicU64,
    head: AtomicU32,
    waiting: AtomicBool,
    slots: Slots,
}

// Each direction has one writer. A player's replies are much smaller bursts,
// but together the players can fill the server's one UDP socket in a frame.
#[repr(C)]
struct Pair {
    reply: AtomicU64,
    // Both handles in the player's process. The server keeps its own copy
    // of the player's event until the player leaves.
    player_event: AtomicUsize,
    server_event: AtomicUsize,
    player: Ring<[UnsafeCell<Datagram>; 512]>,
    server: Ring<[UnsafeCell<Datagram>; 64]>,
}

fn route(src: u16, dest: u16) -> u64 {
    (src as u64) << 48 | (dest as u64) << 32
}

struct Map {
    at: usize,
    // On the server, the player who got this mapping. Zero on the player.
    player: u32,
    child: Option<Arc<OwnedHandle>>,
}
impl Drop for Map {
    fn drop(&mut self) {
        source::unmap(self.at);
    }
}
impl Map {
    fn view(file: &OwnedHandle) -> Option<Self> {
        // SAFETY: the server made this section for one Pair.
        let handle = file.as_raw_handle();
        let view = unsafe { MapViewOfFile(handle, FILE_MAP_WRITE, 0, 0, size_of::<Pair>()) };
        if view.Value.is_null() {
            return None;
        }
        Some(Self {
            at: view.Value as usize,
            player: 0,
            child: None,
        })
    }

    fn pair(&self) -> &Pair {
        // SAFETY: both processes map an initially zero Pair for the lifetime of this owner.
        unsafe { &*(self.at as *const Pair) }
    }

    fn ended(&self) -> bool {
        // SAFETY: this mapping owns the process handle.
        self.child.as_ref().is_some_and(|child| unsafe {
            WaitForSingleObject(child.as_raw_handle(), 0) == WAIT_OBJECT_0
        })
    }

    fn join(self) {
        let links = LINKS.get_or_init(Mutex::default);
        links.lock().unwrap().peers.push(Link {
            file: Arc::new(self),
            event: None,
        });
    }
}

struct Link {
    file: Arc<Map>,
    event: Option<OwnedHandle>,
}

#[derive(Default)]
struct Links {
    peers: Vec<Link>,
    sent: Counts,
    heard: Counts,
}

// Socket traffic can predate the first shared packet. Keep only the most
// recent routes, since a plain UDP peer need never offer a queue.
#[derive(Default)]
struct Counts(VecDeque<(u64, u32)>);

impl Counts {
    fn take(&mut self, key: u64) -> u32 {
        let Some(i) = self.0.iter().position(|&(k, _)| k == key) else {
            return 0;
        };
        self.0.remove(i).unwrap().1
    }

    fn note(&mut self, key: u64, n: u32) {
        if self.0.len() == renium_ipc::MAX_TEST_CLIENTS {
            self.0.pop_front();
        }
        self.0.push_back((key, n));
    }

    fn count(&mut self, key: u64) {
        let n = self.take(key);
        self.note(key, n + 1);
    }
}

static LINKS: OnceLock<Mutex<Links>> = OnceLock::new();

pub struct Offer {
    pub file: OwnedHandle,
    map: Map,
}

/// All players inherit their queues. Only the ones started early have a command pipe.
pub fn offer(role: renium_ipc::PlayRole) -> Option<Offer> {
    if role != renium_ipc::PlayRole::Client
        || crate::window::wine().is_none()
        || !crate::headless::no_shell()
        || !Speed::Loopback.on()
        || !Speed::PlayerDatagrams.on()
    {
        return None;
    }
    let (at, file) = source::allocate(size_of::<Pair>())?;
    let map = Map {
        at,
        player: 0,
        child: None,
    };
    // SAFETY: only the duplicate carrying the right to map the queues is inherited.
    let here = unsafe { GetCurrentProcess() };
    let handle = crate::launch::duplicate(file.as_raw_handle(), here, FILE_MAP_WRITE, 1).ok()?;
    Some(Offer {
        file: unsafe { OwnedHandle::from_raw_handle(handle) },
        map,
    })
}

impl Offer {
    pub fn attach(mut self, pid: u32, child: Arc<OwnedHandle>) {
        self.map.child = Some(child);
        self.map.player = pid;
        self.map.join();
    }
}

/// A later player can bind the same port. Retire both directions and any unclaimed offer.
pub fn leave(player: u32, clean: bool) {
    retire(&mut ports(), player, clean);
}

fn retire(ports: &mut [Port], player: u32, clean: bool) {
    let Some(links) = LINKS.get() else { return };
    let mut links = links.lock().unwrap();
    links.peers.retain(|link| link.file.player != player);
    for p in ports {
        p.inbox.retain_mut(|rx| {
            if rx.file.player != player {
                return true;
            }
            // As with UDP, an orderly close leaves the last messages to be read.
            while clean && rx.pending() {
                rx.pop(|from, bytes| {
                    if p.held + bytes.len() <= p.room {
                        p.held += bytes.len();
                        p.queue.push_back((from, bytes.into()));
                    }
                    0
                });
            }
            links.sent.take(route(rx.dest, rx.src));
            false
        });
    }
}

pub fn accept(file: OwnedHandle) {
    if let Some(rx) = Map::view(&file) {
        rx.join();
    }
}

pub(super) struct Inbox {
    file: Arc<Map>,
    heard: u32,
    checking: Option<u64>,
    pub(super) src: u16,
    dest: u16,
}

impl Drop for Inbox {
    fn drop(&mut self) {
        self.ring().state.fetch_and(TAIL, AcqRel);
    }
}

/// Exchange only the right to signal the two loops. Both work through
/// Winsock until their first real packet from the other end.
fn claim(src: u16, own: u16, event: usize) -> Option<Inbox> {
    let mut links = LINKS.get()?.lock().unwrap();
    let key = route(src, own);
    let Some(link) = links.peers.iter_mut().find(|link| {
        let reply = link.file.pair().reply.load(Acquire);
        if link.file.player == 0 {
            reply == 0
        } else {
            link.event.is_none() && reply == key
        }
    }) else {
        links.heard.count(key);
        return None;
    };
    let pair = link.file.pair();
    if let Some(child) = &link.file.child {
        // SAFETY: the player advertised its permanent loop event before its route.
        let here = unsafe { GetCurrentProcess() };
        let theirs = pair.player_event.load(Relaxed) as HANDLE;
        let child = child.as_raw_handle();
        let handle =
            crate::launch::duplicate_from(child, theirs, here, EVENT_MODIFY_STATE, 0).ok()?;
        link.event = Some(unsafe { OwnedHandle::from_raw_handle(handle) });
        let wake = crate::launch::duplicate(event as HANDLE, child, EVENT_MODIFY_STATE, 0).ok()?;
        pair.server_event.store(wake as usize, Release);
    } else {
        pair.player_event.store(event, Relaxed);
        pair.reply.store(route(own, src), Release);
    }
    Some(Inbox {
        file: link.file.clone(),
        heard: links.heard.take(key),
        checking: None,
        src,
        dest: own,
    })
}

pub(super) fn open(p: &mut Port, (ip, src): Address) {
    let Some((host, own)) = p.at else { return };
    if ip != LOCALHOST
        || ![0, LOCALHOST].contains(&host)
        || p.peer.is_some_and(|peer| peer != (ip, src))
    {
        return;
    }
    // A replacement can reuse the port before the watcher runs, even mid-burst.
    if let Some(rx) = p.inbox.iter().find(|rx| rx.src == src && rx.file.ended()) {
        let player = rx.file.player;
        retire(std::slice::from_mut(p), player, true);
    }
    let rx = if let Some(rx) = p.inbox.iter_mut().find(|rx| rx.src == src) {
        rx
    } else {
        let Some(rx) = claim(src, own, p.of.events[0]) else {
            return;
        };
        p.inbox.push_back(rx);
        p.inbox.back_mut().unwrap()
    };
    rx.heard += 1;
    rx.checking = None;
    if !rx.pending() {
        rx.ring().state.fetch_or(route(src, own), Release);
    }
}

impl Inbox {
    fn ring(&self) -> &Ring {
        let pair = self.file.pair();
        if self.file.player == 0 {
            &pair.player
        } else {
            &pair.server
        }
    }

    pub fn matches(&self, at: Option<Address>, peer: Option<Address>) -> bool {
        peer.is_none_or(|peer| peer == (LOCALHOST, self.src))
            && at.is_some_and(|(host, port)| [0, LOCALHOST].contains(&host) && port == self.dest)
    }

    pub fn pending(&self) -> bool {
        let q = self.ring();
        q.state.load(Acquire) as u32 != q.head.load(Relaxed)
    }

    pub fn pause(&self) -> bool {
        let q = self.ring();
        // Never switch a pending burst back to Winsock. An older datagram may still be there.
        let state = q.state.load(Acquire);
        state as u32 != q.head.load(Relaxed)
            || q.state
                .compare_exchange(state, state & TAIL, AcqRel, Relaxed)
                .is_err()
    }

    pub fn sleep(&self) -> bool {
        if self.file.pair().server_event.load(Acquire) == 0 {
            return self.pause();
        }
        // Either this final check sees the publication, or the writer sees the event.
        let q = self.ring();
        q.waiting.store(true, SeqCst);
        q.state.load(SeqCst) as u32 != q.head.load(Relaxed)
    }

    fn older(&self) -> bool {
        self.front()
            .is_some_and(|packet| packet.before > self.heard)
    }

    pub fn check_socket(&mut self, received: u64) -> bool {
        // A counted send can fail or be dropped. Give the other players
        // one round of deliveries to bring an earlier packet to the front.
        self.older()
            && received - *self.checking.get_or_insert(received)
                < renium_ipc::MAX_TEST_CLIENTS as u64
    }

    pub fn before_fallback(&self) -> bool {
        self.ring().state.load(Acquire) & !TAIL == 0 && self.pending() && !self.older()
    }

    fn front(&self) -> Option<&Datagram> {
        let q = self.ring();
        let head = q.head.load(Relaxed);
        if q.state.load(Acquire) as u32 == head {
            return None;
        }
        // SAFETY: only this loop reads the slot, after publication and until head advances.
        Some(unsafe { &*q.slots[head as usize % q.slots.len()].get() })
    }

    /// Take one pending datagram under the ports lock.
    pub fn pop(&mut self, receive: impl FnOnce(Address, &[u8]) -> i32) -> i32 {
        self.heard = 0;
        self.checking = None;
        let q = self.ring();
        let head = q.head.load(Relaxed);
        let packet = self.front().unwrap();
        let result = receive((LOCALHOST, self.src), &packet.data[..packet.len as usize]);
        q.head.store(head.wrapping_add(1), Release);
        result
    }
}

/// # Safety
/// The caller's WSASendMsg buffers, totalling len.
pub(super) unsafe fn send(src: u16, dest: u16, parts: &[WSABUF], len: usize) -> Option<usize> {
    let mut links = LINKS.get()?.lock().unwrap();
    let Links { peers, sent, .. } = &mut *links;
    let route = route(src, dest);
    let active = peers.iter().find_map(|tx| {
        let pair = tx.file.pair();
        let q: &Ring = if tx.file.player == 0 {
            &pair.server
        } else {
            &pair.player
        };
        let state = q.state.load(Acquire);
        (state & !TAIL == route).then_some((tx, q, state))
    });
    let Some((tx, q, state)) = active else {
        sent.count(route);
        return None;
    };
    let before = sent.take(route);
    // SAFETY: this is the only sender under LINKS.
    let Some(n) = (unsafe { q.push(state, parts, len, before) }) else {
        sent.note(route, before + 1);
        return None;
    };
    if q.waiting.swap(false, SeqCst) {
        let event = match &tx.event {
            Some(handle) => handle.as_raw_handle(),
            None => tx.file.pair().server_event.load(Acquire) as HANDLE,
        };
        // SAFETY: the receiver only arms the wake after both events are in place.
        unsafe { SetEvent(event) };
    }
    Some(n)
}

impl Ring {
    /// # Safety
    /// One sender. The buffers contain len bytes.
    unsafe fn push(&self, state: u64, parts: &[WSABUF], len: usize, before: u32) -> Option<usize> {
        let tail = state as u32;
        if len > WIDTH || tail.wrapping_sub(self.head.load(Acquire)) as usize >= self.slots.len() {
            // Keep the rest of the burst on the socket until the player catches up.
            self.state.fetch_and(TAIL, Release);
            return None;
        }
        // SAFETY: the reader released this slot and cannot see it again until publication.
        let slot = unsafe { &mut *self.slots[tail as usize % self.slots.len()].get() };
        let mut dst = &mut slot.data[..len];
        for b in parts.iter().filter(|b| b.len != 0) {
            let n = b.len as usize;
            // SAFETY: caller contract.
            dst[..n].copy_from_slice(unsafe { std::slice::from_raw_parts(b.buf, n) });
            dst = &mut dst[n..];
        }
        slot.len = len as u16;
        slot.before = before;
        let next = state & !TAIL | tail.wrapping_add(1) as u64;
        self.state
            .compare_exchange(state, next, SeqCst, Relaxed)
            .ok()?;
        Some(len)
    }
}

#[cfg(test)]
pub(super) fn exited_after_first_reply(p: &mut Port, src: u16) {
    let dest = p.at.unwrap().1;
    let (at, _file) = source::allocate(size_of::<Pair>()).unwrap();
    // SAFETY: a signalled event stands in for the exited process until the watcher runs.
    let exited = unsafe { CreateEventW(std::ptr::null(), 1, 1, std::ptr::null()) };
    assert!(!exited.is_null());
    let file = Arc::new(Map {
        at,
        player: 1,
        child: Some(Arc::new(unsafe { OwnedHandle::from_raw_handle(exited) })),
    });
    file.pair().player.state.store(route(dest, src), Release);
    let mut links = LINKS.get_or_init(Mutex::default).lock().unwrap();
    links.peers.push(Link {
        file: file.clone(),
        event: None,
    });
    p.inbox.push_back(Inbox {
        file,
        src,
        dest,
        heard: 1,
        checking: None,
    });
}

#[test]
fn publication_and_sleep_cannot_miss_each_other() {
    let (at, file) = source::allocate(size_of::<Pair>()).unwrap();
    let tx = Map {
        at,
        player: 1,
        child: None,
    };
    let mut rx = Inbox {
        heard: 1,
        checking: None,
        file: Arc::new(Map::view(&file).unwrap()),
        src: 3,
        dest: 4,
    };
    let q: &Ring = &tx.pair().player;
    let mut data = *b"abc";
    let one = WSABUF {
        buf: data.as_mut_ptr(),
        len: 3,
    };
    let active = route(3, 4) | TAIL;
    q.head.store(u32::MAX, Relaxed);
    q.state.store(active, Release);
    // The player parks while the server is copying. The server must use Winsock.
    assert!(!rx.pause());
    // SAFETY: this test is the only sender and the buffer has three bytes.
    assert_eq!(unsafe { q.push(active, &[one], 3, 0) }, None);
    assert!(!rx.pending());
    // Publication wins this time, including as both counters wrap.
    q.state.store(active, Release);
    assert_eq!(unsafe { q.push(active, &[one], 3, 2) }, Some(3));
    // A second packet on the socket must not wait behind the rest of the burst.
    assert!(rx.pause());
    assert!(rx.check_socket(1));
    assert!(!rx.check_socket(1 + renium_ipc::MAX_TEST_CLIENTS as u64));
    rx.heard += 1;
    assert!(!rx.older());
    assert_eq!(q.state.load(Acquire), route(3, 4));
    rx.pop(|from, bytes| {
        assert_eq!(from, (LOCALHOST, 3));
        assert_eq!(bytes, b"abc");
        0
    });
    assert!(!rx.pending());
    // Once the wake events are available the sender can keep using the queue.
    tx.pair().server_event.store(1, Release);
    assert!(!rx.sleep());
    assert!(q.waiting.load(Acquire));
    assert_eq!(q.state.load(Acquire), route(3, 4));
}
