//! Whether a server that says nothing is still there.
//!
//! One that takes long and one behind a line that broke unnoticed look the same: a proxy, a VPN or a
//! router close by goes on confirming what Studio sends. HTTP/2 has a question that each server
//! answers at once, whatever else it is doing, and Studio's curl knows it but never asks.
use super::*;

/// The functions in curl's table for HTTP/2, counted in pointers. Each gets the connection and a
/// request first.
const SEND: usize = 8;
const RECEIVE: usize = 9;
const CONTROL: usize = 10;
const PING: usize = 12;
/// `CF_CTRL_FLUSH`: what waits goes out.
const FLUSH: usize = 258;

type Function = unsafe extern "C" fn(usize, usize, usize, usize, usize, usize) -> usize;

static TABLE: AtomicUsize = AtomicUsize::new(0);
static GENUINE: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

thread_local! {
    static BUSY: Cell<usize> = const { Cell::new(0) };
}

/// # Safety
/// The manifest's table in the mapped host image, which has not started yet.
pub unsafe fn install(table: usize) {
    let hooks = [
        (SEND, send as *const () as usize),
        (RECEIVE, receive as *const () as usize),
    ];
    for ((at, hook), genuine) in hooks.into_iter().zip(&GENUINE) {
        let slot = table + 8 * at;
        // SAFETY: caller contract.
        genuine.store(unsafe { *(slot as *const usize) }, Release);
        // SAFETY: as above.
        if !unsafe { patch_code(slot, &hook.to_ne_bytes()) } {
            return;
        }
    }
    TABLE.store(table, Release);
}

/// The HTTP/2 connection for which curl is at its socket just now, or 0. It lives until curl closes
/// that socket.
pub fn connection() -> usize {
    BUSY.get()
}

unsafe fn through(function: usize, a: [usize; 6]) -> usize {
    let before = BUSY.replace(a[0]);
    // SAFETY: curl's own function with its own arguments. It takes no more than these.
    let r = unsafe {
        let genuine: Function = std::mem::transmute(GENUINE[function].load(Acquire));
        genuine(a[0], a[1], a[2], a[3], a[4], a[5])
    };
    BUSY.set(before);
    r
}

unsafe extern "C" fn send(a: usize, b: usize, c: usize, d: usize, e: usize, f: usize) -> usize {
    // SAFETY: the caller's own arguments.
    unsafe { through(0, [a, b, c, d, e, f]) }
}

unsafe extern "C" fn receive(a: usize, b: usize, c: usize, d: usize, e: usize, f: usize) -> usize {
    // SAFETY: the caller's own arguments.
    unsafe { through(1, [a, b, c, d, e, f]) }
}

/// Asks the server at the other end of the connection for a sign of life.
///
/// # Safety
/// A connection of curl's whose socket is open and a request that curl has, both while it does
/// nothing else and nobody else can call it.
pub unsafe fn ask(connection: usize, request: usize) {
    let table = TABLE.load(Acquire);
    if table == 0 {
        return;
    }
    // SAFETY: caller contract. A failure shows at the next request there.
    unsafe {
        let function =
            |at: usize| -> Function { std::mem::transmute(*(table as *const usize).add(at)) };
        function(PING)(connection, request, 0, 0, 0, 0);
        function(CONTROL)(connection, request, FLUSH, 0, 0, 0);
    }
}
