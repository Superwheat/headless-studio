//! While a headless player on Wine is reading a burst from its own server, put
//! the datagrams in a shared queue. The first one always goes through Winsock.
//! So does the next one after the player goes to sleep, to wake it as usual.
use super::*;
use crate::patch::source;
use std::cell::UnsafeCell;
use std::fmt::Write;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64};
use windows_sys::Win32::System::Memory::{FILE_MAP_WRITE, MapViewOfFile};

const COUNT: u32 = 512;
const TAIL: u64 = u32::MAX as u64;
const WIDTH: usize = 1534;

#[repr(C)]
struct Datagram {
    len: u16,
    data: [u8; WIDTH],
}

#[repr(C)]
struct Ring {
    // The high half holds both ports, or zero when delivery is through Winsock.
    // The low half is the number published. Change them in one operation so
    // publishing cannot race the player's last check before it waits.
    state: AtomicU64,
    head: AtomicU32,
    slots: [UnsafeCell<Datagram>; COUNT as usize],
}

fn route(src: u16, dest: u16) -> u64 {
    (src as u64) << 48 | (dest as u64) << 32
}

struct Map(usize);
impl Drop for Map {
    fn drop(&mut self) {
        source::unmap(self.0);
    }
}
impl Map {
    fn view(file: &OwnedHandle) -> Option<Self> {
        // SAFETY: the server made this section for one Ring.
        let handle = file.as_raw_handle();
        let view = unsafe { MapViewOfFile(handle, FILE_MAP_WRITE, 0, 0, size_of::<Ring>()) };
        (!view.Value.is_null()).then_some(Self(view.Value as usize))
    }

    fn ring(&self) -> &Ring {
        // SAFETY: both processes map an initially zero Ring for the lifetime of this owner.
        unsafe { &*(self.0 as *const Ring) }
    }
}

static IN: OnceLock<Mutex<Option<Map>>> = OnceLock::new();
static OUT: OnceLock<Mutex<Vec<Map>>> = OnceLock::new();

pub fn offer(child: HANDLE, command: &mut String) {
    if crate::window::wine().is_none()
        || !crate::headless::no_shell()
        || !Speed::Loopback.on()
        || !Speed::PlayerDatagrams.on()
    {
        return;
    }
    let Some((at, file)) = source::allocate(size_of::<Ring>()) else {
        return;
    };
    let tx = Map(at);
    let Ok(map) = crate::launch::duplicate(file.as_raw_handle(), child, FILE_MAP_WRITE, 0) else {
        return;
    };
    let _ = write!(command, "\0p={}", map as usize);
    OUT.get_or_init(Mutex::default).lock().unwrap().push(tx);
}

pub fn accept(command: &mut String) {
    if let Some((before, rest)) = command.rsplit_once("\0p=")
        && let Ok(map) = rest.parse::<usize>()
    {
        command.truncate(before.len());
        // SAFETY: the server duplicated this handle into this player once.
        let file = unsafe { OwnedHandle::from_raw_handle(map as HANDLE) };
        let _ = IN.set(Mutex::new(Map::view(&file)));
    }
}

pub(super) struct Inbox {
    file: Map,
    src: u16,
    dest: u16,
}

impl Drop for Inbox {
    fn drop(&mut self) {
        self.pause();
    }
}

/// Never learn a route from a send. First hear the server on the player's own socket.
pub(super) fn open(p: &mut Port, (ip, src): Address) {
    let Some(input) = IN.get() else { return };
    let Some((host, own)) = p.at else { return };
    if ip != LOCALHOST
        || ![0, LOCALHOST].contains(&host)
        || p.peer.is_some_and(|peer| peer != (ip, src))
    {
        return;
    }
    if p.inbox.is_none()
        && let Some(file) = input.lock().unwrap().take()
    {
        p.inbox = Some(Inbox {
            file,
            src,
            dest: own,
        });
    }
    if let Some(rx) = &p.inbox
        && rx.src == src
    {
        rx.file.ring().state.fetch_or(route(src, own), Release);
    }
}

impl Inbox {
    pub fn matches(&self, p: &Port) -> bool {
        p.peer.is_none_or(|peer| peer == (LOCALHOST, self.src))
            && p.at
                .is_some_and(|(host, port)| [0, LOCALHOST].contains(&host) && port == self.dest)
    }

    pub fn pending(&self) -> bool {
        let q = self.file.ring();
        q.state.load(Acquire) as u32 != q.head.load(Relaxed)
    }

    pub fn pause(&self) -> bool {
        let q = self.file.ring();
        q.state.fetch_and(TAIL, AcqRel) as u32 != q.head.load(Relaxed)
    }

    pub fn pop(&mut self, receive: impl FnOnce(Address, &[u8]) -> i32) -> Option<i32> {
        if !self.pending() {
            return None;
        }
        let q = self.file.ring();
        let head = q.head.load(Relaxed);
        // SAFETY: only this loop reads the slot, after publication and until head advances.
        let packet = unsafe { &*q.slots[(head % COUNT) as usize].get() };
        let result = receive((LOCALHOST, self.src), &packet.data[..packet.len as usize]);
        q.head.store(head.wrapping_add(1), Release);
        Some(result)
    }
}

/// # Safety
/// The caller's WSASendMsg buffers, totalling len.
pub(super) unsafe fn send(src: u16, dest: u16, parts: &[WSABUF], len: usize) -> Option<usize> {
    let outputs = OUT.get()?.lock().unwrap();
    let route = route(src, dest);
    let (q, state) = outputs.iter().find_map(|tx| {
        let q = tx.ring();
        let state = q.state.load(Acquire);
        (state & !TAIL == route).then_some((q, state))
    })?;
    // SAFETY: this is the only sender under OUT.
    unsafe { q.push(state, parts, len) }
}

impl Ring {
    /// # Safety
    /// One sender. The buffers contain len bytes.
    unsafe fn push(&self, state: u64, parts: &[WSABUF], len: usize) -> Option<usize> {
        let tail = state as u32;
        if len > WIDTH || tail.wrapping_sub(self.head.load(Acquire)) >= COUNT {
            // Keep the rest of the burst on the socket until the player catches up.
            self.state.fetch_and(TAIL, Release);
            return None;
        }
        // SAFETY: the reader released this slot and cannot see it again until publication.
        let slot = unsafe { &mut *self.slots[(tail % COUNT) as usize].get() };
        let mut dst = &mut slot.data[..len];
        for b in parts.iter().filter(|b| b.len != 0) {
            let n = b.len as usize;
            // SAFETY: caller contract.
            dst[..n].copy_from_slice(unsafe { std::slice::from_raw_parts(b.buf, n) });
            dst = &mut dst[n..];
        }
        slot.len = len as u16;
        let next = state & !TAIL | tail.wrapping_add(1) as u64;
        self.state
            .compare_exchange(state, next, Release, Relaxed)
            .ok()?;
        Some(len)
    }
}

#[test]
fn publication_and_sleep_cannot_miss_each_other() {
    let (at, file) = source::allocate(size_of::<Ring>()).unwrap();
    let tx = Map(at);
    let mut rx = Inbox {
        file: Map::view(&file).unwrap(),
        src: 3,
        dest: 4,
    };
    let q = tx.ring();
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
    assert_eq!(unsafe { q.push(active, &[one], 3) }, None);
    assert!(!rx.pending());
    // Publication wins this time, including as both counters wrap.
    q.state.store(active, Release);
    assert_eq!(unsafe { q.push(active, &[one], 3) }, Some(3));
    assert!(rx.pause());
    assert_eq!(
        rx.pop(|from, bytes| {
            assert_eq!(from, (LOCALHOST, 3));
            assert_eq!(bytes, b"abc");
            0
        }),
        Some(0)
    );
    assert!(!rx.pending());
}
