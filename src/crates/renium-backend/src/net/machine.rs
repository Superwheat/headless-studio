//! Observe only the allowance on Studio's machine checks. Neither the checks
//! themselves nor Studio's handling of their replies changes.
use super::*;

pub const HEADER_FUNCTION: u32 = 20079;
static CALLBACK: OnceLock<usize> = OnceLock::new();
thread_local! {
    static LAST: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
}

// Studio sets the header callback anew before the URL, even on a reused handle.
pub fn remember(handle: usize, callback: usize) {
    LAST.set((handle, callback));
}

pub fn observe(handle: usize, url: &[u8]) -> Option<usize> {
    let (easy, callback) = LAST.take();
    (easy == handle
        && callback != 0
        && url.starts_with(MACHINE)
        && *CALLBACK.get_or_init(|| callback) == callback)
        .then_some(header as *const () as usize)
}

#[derive(Default, Clone, Copy)]
struct Limit {
    left: Option<u32>,
    reset: Option<u32>,
    retry: u32,
}

impl Limit {
    fn read(&mut self, field: &[u8]) -> Option<(u32, u32)> {
        let number = |name: &[u8]| {
            if !starts_with_ci(field, name) {
                return None;
            }
            std::str::from_utf8(&field[name.len()..])
                .ok()?
                .trim()
                .parse::<u32>()
                .ok()
        };
        if field.starts_with(b"HTTP/") {
            *self = Self::default();
        } else if let Some(n) = number(b"x-ratelimit-remaining:") {
            self.left = Some(n);
        } else if let Some(n) = number(b"x-ratelimit-reset:") {
            self.reset = Some(n);
        } else if let Some(n) = number(b"retry-after:") {
            self.retry = n;
        } else if field == b"\r\n" {
            return if self.retry > 0 {
                Some((0, self.retry.max(self.reset.unwrap_or_default())))
            } else {
                Some((self.left?, self.reset?))
            };
        }
        None
    }
}

unsafe extern "C" fn header(p: *mut u8, size: usize, count: usize, user: *mut c_void) -> usize {
    // One machine check at a time in this engine. Each status line starts a new reply.
    thread_local!(static LIMIT: Cell<Limit> = Cell::default());
    let mut limit = LIMIT.get();
    // SAFETY: curl supplies one complete header line. We pass it straight to the
    // callback for which we installed this one, with the original user pointer.
    unsafe {
        if let Some((left, seconds)) = limit.read(std::slice::from_raw_parts(p, size * count)) {
            renium_ipc::machine_checks::report(left, seconds);
        }
        LIMIT.set(limit);
        let forward: unsafe extern "C" fn(*mut u8, usize, usize, *mut c_void) -> usize =
            std::mem::transmute(*CALLBACK.get().unwrap());
        forward(p, size, count, user)
    }
}

#[test]
fn the_allowance_belongs_to_one_reply_and_respects_retry_after() {
    let mut limit = Limit::default();
    limit.read(b"X-RateLimit-Remaining: 78\r\n");
    limit.read(b"HTTP/2 429\r\n");
    limit.read(b"x-ratelimit-reset: 2\r\n");
    assert_eq!(limit.read(b"\r\n"), None);
    limit.read(b"HTTP/2 200\r\n");
    limit.read(b"X-RateLimit-Reset: 4\r\n");
    limit.read(b"X-RateLimit-Remaining: 2\r\n");
    assert_eq!(limit.read(b"\r\n"), Some((2, 4)));
    limit.read(b"HTTP/2 429\r\n");
    limit.read(b"X-RateLimit-Remaining: 0\r\n");
    limit.read(b"Retry-After: 5\r\n");
    assert_eq!(limit.read(b"\r\n"), Some((0, 5)));
}
