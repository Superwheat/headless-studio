//! Serializes startup sign-in across concurrent Renium backend processes.
//!
//! Studio's startup login refreshes a rotating OAuth2 token that lasts less than 60 s and immediately
//! calls `/oauth/v1/userinfo`. Two hosted engines starting together then both refresh the token,
//! invalidating the second's access token; its 401 on `userinfo` triggers
//! `Deleting and logging out security cookies` and signs the machine out.
//!
//! While the sign-in runs out, a session-scoped named kernel mutex (`Local\ReniumStudioSignInLock`)
//! ensures at most one engine is between `ILoginController::login` (the main window is built by then,
//! and nothing before used the sign-in) and `UserContextController::userContextInitialized` (Roblox answered
//! `userinfo`). An owner thread holds the mutex so `leave()` can release it from any thread, and
//! the kernel wakes the next waiter with `WAIT_ABANDONED` if the holder crashes or is killed.
//!
//! A normal Studio in which rbx works takes turns too (its `renium_sign_in_windows.h`): the holder
//! has that mutex as well, and does not begin while another Studio renews the sign-in.
//!
//! Studio signs the user out, here and at Roblox, whenever that login fails, also when nobody
//! answered. Here only Roblox's own refusal does: after anything else the saved sign-in stays, the
//! shell says that it waits for the internet, and the login starts again after growing pauses.
//!
//! Studio keeps the sign-ins of several accounts, each under names with the user's number, and one
//! note of who is signed in now, which it reads once at its start. An engine whose driver names an
//! account (`RENIUM_ACCOUNT`) has a note of its own, so each can work with another account.
use crate::trace::{self, line};
use crate::worker::code;
use core::ffi::c_void;
use renium_ipc::{LoginAction, LoginWait, Message, Secret};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::*};
use std::sync::{Condvar, Mutex, Once, OnceLock, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_NOT_FOUND, GetLastError, HANDLE, SetLastError, WAIT_ABANDONED,
    WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Credentials::{
    CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW,
};
use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
use windows_sys::Win32::System::Threading::{
    CreateEventW, CreateMutexW, INFINITE, OpenMutexW, ReleaseMutex, SetEvent, WaitForSingleObject,
};

const MUTEX_NAME: &str = "Local\\ReniumStudioSignInLock";
const TURN_NAME: &str = "www.roblox.com-ReniumRenewalTurn";
/// Studio holds it while it renews the sign-in.
const RENEWAL_NAME: &str = "www.roblox.com-RefreshingAccessTokenMutex-Studio";
const WAIT_LIMIT: Duration = Duration::from_secs(46);
const TURN_LIMIT: Duration = Duration::from_secs(25);
/// An engine with files of its own never goes on without its turn (see `hold`). It waits for as long as
/// others that are slow on a busy computer may take.
const PATIENT: Duration = Duration::from_secs(600);
/// A login renews a sign-in that lasts less than 60 s; the rest is for the login itself.
const RENEWED_AT: i64 = 120;
/// How long a saved sign-in is looked for before there is none; longer where somebody was signed in.
const MISSING: Duration = Duration::from_millis(250);
const BACKOFF_SECS: [u64; 5] = [2, 4, 8, 15, 30];
const BACKOFF_RESET: Duration = Duration::from_secs(60);
/// Studio gives a token request 3 s. An answer that comes later is lost, and with it the new
/// sign-in that replaces the used one. Its login waits 25 s for the whole.
const TOKEN_LIMIT_MS: u32 = 20_000;

#[derive(Default, serde::Deserialize)]
#[serde(default)]
pub struct Rules {
    login_slot: u32,
    login_fn: u32,
    reauth_slot: u32,
    reauth_fn: u32,
    reason: u32,
    token_limit: u32,
    forget_fn: u32,
    give_up_fn: u32,
    authorize_url: u32,
    receive_code: u32,
    await_browser: u32,
}

struct RetryState {
    in_flight: bool,
    closing: bool,
    generation: u64,
    attempt: usize,
    last_failure: Option<Instant>,
    pending: Option<(u64, Instant)>,
}

/// What Studio saves of a user has a name that begins like this.
const SAVED_AS: &str = "https://www.roblox.com:RobloxStudioAuth";
/// The account that the driver names, by its number. None is for a login that adds one.
static ACCOUNT: OnceLock<Mutex<Option<&'static str>>> = OnceLock::new();

/// 1 once this engine takes its turn: rbx's check reads it from outside.
#[unsafe(no_mangle)]
pub static RENIUM_SIGN_IN_TURN: AtomicU32 = AtomicU32::new(0);
/// The engines of a test take turns as well, so nobody has to wait before a test starts.
#[unsafe(no_mangle)]
pub static RENIUM_TEST_SIGN_IN_TURN: AtomicU32 = AtomicU32::new(1);
static GUARDED: OnceLock<()> = OnceLock::new();
static WORKER: Once = Once::new();
static GATE: Gate = Gate(AtomicUsize::new(0));
static TURN: Gate = Gate(AtomicUsize::new(0));
static LOGIN_GENUINE: AtomicUsize = AtomicUsize::new(0);
static LOGIN_IFACE: AtomicUsize = AtomicUsize::new(0);
static REAUTH_GENUINE: AtomicUsize = AtomicUsize::new(0);
static REASON_AT: AtomicUsize = AtomicUsize::new(0);
/// Why the token request failed, while its callback runs.
static REASON: Mutex<Option<String>> = Mutex::new(None);
/// The engine signs in with the saved sign-in.
static SAVED: AtomicBool = AtomicBool::new(false);
/// Roblox refused a renewal once. Another Studio may have replaced it.
static REFUSED: AtomicBool = AtomicBool::new(false);
/// The renewal can succeed and the identity check still return 401.
static USER_REJECTED: AtomicBool = AtomicBool::new(false);
/// The shell says that Renium waits for the internet.
static WAITING: AtomicBool = AtomicBool::new(false);
/// `authorize_url`, `receive_code` and `await_browser` of `LoginController`.
static PAGE: OnceLock<[usize; 3]> = OnceLock::new();
/// The engine waits for a login.
static SIGNED_OUT: AtomicBool = AtomicBool::new(false);
static ASKED: AtomicBool = AtomicBool::new(false);
/// The login the engine waits for adds an account.
static ADDING: AtomicBool = AtomicBool::new(false);
/// The engine works on an answer.
static ANSWERED: AtomicBool = AtomicBool::new(false);
static RETRY: (Mutex<RetryState>, Condvar) = (
    Mutex::new(RetryState {
        in_flight: false,
        closing: false,
        generation: 0,
        attempt: 0,
        last_failure: None,
        pending: None,
    }),
    Condvar::new(),
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Acquired,
    Abandoned,
    TimedOut,
    Failed,
}

pub struct Gate(AtomicUsize);

impl Gate {
    /// Acquire `name` on an owner thread so `release()` works from any thread.
    pub fn acquire(name: &str, timeout: Duration) -> (Self, Outcome) {
        Self::waiting(name, timeout, |_| {})
    }

    fn waiting(name: &str, timeout: Duration, notify: impl Fn(LoginWait)) -> (Self, Outcome) {
        let wide = crate::c16(name);
        // SAFETY: manual-reset, initially nonsignaled, unnamed event.
        let ev = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if ev.is_null() {
            return (Self(AtomicUsize::new(0)), Outcome::Failed);
        }
        let ev_raw = ev as usize;
        let ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
        let (tx, rx) = mpsc::sync_channel(1);
        let spawn = std::thread::Builder::new()
            .name("renium-signin".into())
            .spawn(move || {
                let ev = ev_raw as HANDLE;
                // SAFETY: NUL-terminated UTF-16 name; not initially owned.
                let mutex = unsafe { CreateMutexW(std::ptr::null(), 0, wide.as_ptr()) };
                if mutex.is_null() {
                    // SAFETY: valid handle owned by this thread.
                    unsafe { CloseHandle(ev) };
                    let _ = tx.send(Outcome::Failed);
                    return;
                }
                // SAFETY: valid mutex handle owned by this thread until CloseHandle.
                let outcome = match unsafe { WaitForSingleObject(mutex, ms) } {
                    WAIT_OBJECT_0 => Outcome::Acquired,
                    WAIT_ABANDONED => Outcome::Abandoned,
                    WAIT_TIMEOUT => Outcome::TimedOut,
                    _ => Outcome::Failed,
                };
                if !matches!(outcome, Outcome::Acquired | Outcome::Abandoned) {
                    // SAFETY: not owned; close both handles and exit.
                    unsafe {
                        CloseHandle(mutex);
                        CloseHandle(ev);
                    }
                    let _ = tx.send(outcome);
                    return;
                }
                let _ = tx.send(outcome);
                // SAFETY: `ev` stays valid until this thread closes it after wakeup.
                unsafe {
                    WaitForSingleObject(ev, INFINITE);
                    ReleaseMutex(mutex);
                    CloseHandle(mutex);
                    CloseHandle(ev);
                }
            });
        if spawn.is_err() {
            // SAFETY: thread did not start; caller owns `ev`.
            unsafe { CloseHandle(ev) };
            return (Self(AtomicUsize::new(0)), Outcome::Failed);
        }
        // Keep the owner queued while we report the delay. A second wait on
        // the mutex could put us behind others who arrived in the first second.
        let outcome = match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(outcome) => outcome,
            Err(mpsc::RecvTimeoutError::Disconnected) => Outcome::Failed,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                notify(LoginWait::Turn);
                let result = rx.recv().unwrap_or(Outcome::Failed);
                notify(LoginWait::Over);
                result
            }
        };
        let handle = if matches!(outcome, Outcome::Acquired | Outcome::Abandoned) {
            ev_raw
        } else {
            0
        };
        (Self(AtomicUsize::new(handle)), outcome)
    }

    /// Isolated engines share the rotating sign-in even when their files are separate.
    /// Never start a second renewal just because the first one took too long.
    fn hold(&self, gate: Self) {
        let ev = gate.0.swap(0, AcqRel);
        if ev != 0 {
            self.0.store(ev, Release);
        } else if crate::fs::isolate_dir().is_some() {
            trace::fault(
                code::START,
                "Rodium could not use the shared sign-in. Try again.",
            );
        }
    }

    /// Release the held mutex from any thread; idempotent.
    pub fn release(&self) -> bool {
        let ev = self.0.swap(0, AcqRel);
        if ev != 0 {
            // SAFETY: live event handle kept open until the owner thread wakes from it.
            unsafe { SetEvent(ev as HANDLE) };
            true
        } else {
            false
        }
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        self.release();
    }
}

/// Wait until no other engine signs in. Engines log in together, and take turns only while a login
/// may renew the sign-in: Studio does not while it lasts longer. One that failed takes its turn, too.
fn acquire_into_gate(prefix: &str) {
    if GATE.0.load(Acquire) != 0 {
        return;
    }
    let test = crate::LAUNCH.get().is_some_and(|l| l.role.is_some());
    let first = test || prefix.is_empty();
    let started = Instant::now();
    if first {
        wait_for_renewal(started);
        let left = lasts();
        line(format_args!("signin: lasts {left:?} s"));
        if left > Some(RENEWED_AT) {
            return;
        }
    }
    let limit = |shared| match crate::fs::isolate_dir() {
        Some(_) => PATIENT,
        None => shared,
    };
    let (gate, outcome) = Gate::waiting(&turn(MUTEX_NAME), limit(WAIT_LIMIT), |wait| {
        if wait == LoginWait::Turn {
            line(format_args!(
                "signin: {prefix}another window signs in, waiting"
            ));
        }
        // A login that is repeated says already what it waits for.
        if !test && !WAITING.load(Acquire) {
            send(0, Message::LoginWaiting(wait));
        }
    });
    GATE.hold(gate);
    let waited = started.elapsed().as_secs_f64() * 1e3;
    let tail = if outcome == Outcome::TimedOut {
        ", proceeding unserialized"
    } else {
        ""
    };
    line(format_args!(
        "signin: {prefix}{outcome:?} (waited {waited:.1} ms){tail}"
    ));
    let started = Instant::now();
    let (turn, outcome) = Gate::acquire(&turn(TURN_NAME), limit(TURN_LIMIT));
    TURN.hold(turn);
    wait_for_renewal(started);
    line(format_args!(
        "signin: {prefix}turn among all Studios {outcome:?} (waited {:.1} ms)",
        started.elapsed().as_secs_f64() * 1e3
    ));
    if first && lasts() > Some(RENEWED_AT) {
        leave("renewed meanwhile");
    }
}

/// Accounts sign in side by side. The one that every Studio here uses takes turns with them.
fn turn(name: &str) -> String {
    match ACCOUNT.get().map(|own| *own.lock().unwrap()) {
        Some(own) if own != shared_account().as_deref() => {
            format!("{name}-{}", own.unwrap_or("new"))
        }
        _ => name.into(),
    }
}

/// Who is signed in for a Studio that starts without an account of its own.
fn shared_account() -> Option<String> {
    saved_by(read_patiently, "userid", |_, text| text)
}

/// The engine's own note of who is signed in, when `name` asks for that.
///
/// # Safety
/// `name` must end in a NUL.
unsafe fn own_note(name: *const u16) -> Option<&'static Mutex<Option<&'static str>>> {
    let own = ACCOUNT.get()?;
    // SAFETY: caller contract.
    let name = String::from_utf16_lossy(unsafe { crate::fs::wide_slice(name) });
    (name.strip_prefix(SAVED_AS) == Some("userid")).then_some(own)
}

unsafe extern "system" fn read_saved(
    name: *const u16,
    kind: u32,
    flags: u32,
    found: *mut *mut CREDENTIALW,
) -> i32 {
    // SAFETY: the caller's arguments, and what was read, with a value that lives as long.
    unsafe {
        let Some(own) = own_note(name) else {
            return read_patiently(name, kind, flags, found);
        };
        let Some(user) = *own.lock().unwrap() else {
            SetLastError(ERROR_NOT_FOUND);
            return 0;
        };
        // Studio finds nobody signed in when this account is not any more.
        let expires = crate::c16(&format!("{SAVED_AS}expiresAtSecSinceEpoch{user}"));
        let ok = read_patiently(expires.as_ptr(), kind, flags, found);
        if ok != 0 {
            (**found).CredentialBlob = user.as_ptr().cast_mut();
            (**found).CredentialBlobSize = user.len() as u32;
        }
        ok
    }
}

/// Somebody signed in to an engine with an account of its own. The others stay with theirs, unless
/// there is none yet.
unsafe extern "system" fn write_saved(one: *const CREDENTIALW, flags: u32) -> i32 {
    // SAFETY: Studio's own credential, whose lengths and texts are valid.
    unsafe {
        if let Some(own) = own_note((*one).TargetName) {
            let user = text(&*one);
            let keeps = shared_account().is_some_and(|shared| shared != user);
            line(format_args!(
                "signin: signed in, for this engine alone: {keeps}"
            ));
            *own.lock().unwrap() = Some(user.leak());
            if keeps {
                return 1;
            }
        }
        CredWriteW(one, flags)
    }
}

/// Under `RENIUM_ISOLATE_DIR` nothing can delete the saved sign-in of this PC: there the engine's
/// credential store also answers a delete without doing it. A refreshed sign-in is still written,
/// because the old one is no longer valid after a refresh.
unsafe extern "system" fn delete_saved(name: *const u16, kind: u32, flags: u32) -> i32 {
    // SAFETY: the caller's arguments.
    unsafe {
        if crate::fs::isolate_dir().is_some() {
            line(format_args!("signin: kept a saved credential"));
            1
        } else if let Some(own) = own_note(name) {
            *own.lock().unwrap() = None;
            1
        } else {
            CredDeleteW(name, kind, flags)
        }
    }
}

/// Windows can say for some milliseconds that a saved credential does not exist: to all but the first
/// who ask after the computer was started, and while two programs save it. Studio reads whose sign-in
/// is saved only once, at its start: after such an answer nobody is signed in for it until it ends.
unsafe extern "system" fn read_patiently(
    name: *const u16,
    kind: u32,
    flags: u32,
    found: *mut *mut CREDENTIALW,
) -> i32 {
    /// When a sign-in was missing for all that time: then there is none, and the next reads don't wait.
    static NONE: Mutex<Option<Instant>> = Mutex::new(None);
    const PARTS: [&str; 4] = ["userid", "oauth2RefreshToken", "accessToken", "expiresAt"];
    // SAFETY: the caller's arguments; it passes a NUL-terminated name.
    let read = || unsafe {
        let ok = CredReadW(name, kind, flags, found);
        (ok, GetLastError())
    };
    let (mut ok, mut error) = read();
    if ok == 0 {
        // SAFETY: as above.
        let name = String::from_utf16_lossy(unsafe { crate::fs::wide_slice(name) });
        let part = name.strip_prefix(SAVED_AS);
        let part = part.and_then(|part| PARTS.into_iter().find(|p| part.starts_with(p)));
        let mut none = NONE.lock().unwrap();
        if let Some(part) = part
            && none.is_none_or(|at| at.elapsed() > Duration::from_secs(2))
        {
            let started = Instant::now();
            let known = crate::worker::saved_accounts().is_ok_and(|a| !a.is_empty());
            let limit = if known { MISSING * 8 } else { MISSING };
            while ok == 0 && started.elapsed() < limit {
                std::thread::sleep(Duration::from_millis(5));
                (ok, error) = read();
            }
            *none = (ok == 0).then(Instant::now);
            line(format_args!(
                "signin: the saved {part} was missing for {:?}, found: {ok}, error {error}",
                started.elapsed()
            ));
        }
        // SAFETY: only this thread's last error.
        unsafe { SetLastError(error) };
    }
    ok
}

/// # Safety
/// The credential's value must be as long as it says.
unsafe fn text(one: &CREDENTIALW) -> String {
    let size = one.CredentialBlobSize as usize;
    // SAFETY: caller contract.
    let text = unsafe { std::slice::from_raw_parts(one.CredentialBlob, size) };
    String::from_utf8_lossy(text).into_owned()
}

/// Hand the value that Studio saved under `key` to `with`.
fn saved<T>(key: &str, with: impl FnOnce(&mut CREDENTIALW, String) -> T) -> Option<T> {
    saved_by(read_saved, key, with)
}

type Read = unsafe extern "system" fn(*const u16, u32, u32, *mut *mut CREDENTIALW) -> i32;

fn saved_by<T>(
    read: Read,
    key: &str,
    with: impl FnOnce(&mut CREDENTIALW, String) -> T,
) -> Option<T> {
    let name = crate::c16(&format!("{SAVED_AS}{key}"));
    let mut found = std::ptr::null_mut();
    // SAFETY: a NUL-terminated name; what is found is used before it is freed.
    unsafe {
        if read(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) == 0 {
            return None;
        }
        let one = &mut *found;
        let text = text(one);
        let got = with(one, text);
        CredFree(found.cast());
        Some(got)
    }
}

fn expiry() -> Option<String> {
    let user = saved("userid", |_, text| text)?;
    Some(format!("expiresAtSecSinceEpoch{user}"))
}

/// How many seconds the saved sign-in still lasts.
fn lasts() -> Option<i64> {
    let expires = saved(&expiry()?, |_, text| text)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    Some(expires.parse::<i64>().ok()? - now.as_secs() as i64)
}

/// When the sign-in runs out that the last login found.
static FOUND: Mutex<Option<String>> = Mutex::new(None);

/// Roblox did not take what the last login found. Unless somebody has renewed it since, the next
/// one does, with the part of it that lasts.
fn run_out() {
    let found = FOUND.lock().unwrap().take();
    let none = b"0";
    let done = expiry().and_then(|key| {
        saved(&key, |one, text| {
            if found.is_none_or(|found| found != text) {
                return false;
            }
            one.CredentialBlob = none.as_ptr().cast_mut();
            one.CredentialBlobSize = 1;
            // SAFETY: what was read, with a value that lives as long.
            unsafe { CredWriteW(one, 0) != 0 }
        })
    });
    if done == Some(true) {
        line(format_args!("signin: the next login renews"));
    }
}

fn wait_for_renewal(started: Instant) {
    while renews() && started.elapsed() < TURN_LIMIT {
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A server or client may still be renewing the sign-in when Stop
/// asks Studio to end its process directly, without closing its pipe.
pub fn before_terminating_player() {
    if crate::headless::no_shell() {
        wait_for_renewal(Instant::now());
    }
}

/// Another Studio renews the sign-in at this moment.
fn renews() -> bool {
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQueryMutant(h: HANDLE, class: i32, info: *mut c_void, len: u32, out: *mut u32) -> i32;
    }
    const MUTANT_QUERY_STATE: u32 = 1;
    // How often it is free, below 1 while it is held; then two flags.
    let mut state = [1i32, 0];
    // SAFETY: a NUL-terminated name, a handle that lives until it is closed, and `state` has the
    // size of MUTANT_BASIC_INFORMATION.
    unsafe {
        let lock = OpenMutexW(MUTANT_QUERY_STATE, 0, crate::c16(RENEWAL_NAME).as_ptr());
        if !lock.is_null() {
            NtQueryMutant(lock, 0, state.as_mut_ptr().cast(), 8, std::ptr::null_mut());
            CloseHandle(lock);
        }
    }
    state[0] < 1
}

/// Studio's sign-out, and the byte it begins with.
static FORGET: OnceLock<(usize, u8)> = OnceLock::new();

/// Studio signs out by itself, here and at Roblox, when a login fails or Roblox does not know its
/// cookie any more, with a saved sign-in that may still be good or that another Studio has renewed
/// meanwhile. So its sign-out returns at once unless the user asks for it.
fn let_forget(on: bool) -> bool {
    let to = |(at, byte): &(usize, u8)| {
        let byte = if on { *byte } else { 0xc3 };
        // SAFETY: the manifest names the entry of a function without a result.
        unsafe { crate::net::patch_code(*at, &[byte]) }
    };
    FORGET.get().is_some_and(to)
}

/// The user signs out.
pub fn leaving() {
    if crate::fs::isolate_dir().is_none() {
        let_forget(true);
    }
}

pub fn left() {
    let_forget(false);
    cancel_retry("logged out");
}

pub fn guard(base: usize, rules: &Rules) {
    if let Some(named) = trace::env("RENIUM_ACCOUNT") {
        let user = named.parse::<u64>().is_ok().then(|| &*named.leak());
        let _ = ACCOUNT.set(Mutex::new(user));
    }
    if rules.forget_fn != 0 {
        let at = base + rules.forget_fn as usize;
        // SAFETY: the function's first byte.
        let _ = FORGET.set((at, unsafe { *(at as *const u8) }));
    }
    let stays = let_forget(false);
    let redirect = |symbol: &str, hook: usize| {
        // SAFETY: the three below have the signatures of what they stand in for.
        let done = unsafe { crate::iat::redirect(base as _, "ADVAPI32.dll", symbol, hook) };
        matches!(done, Ok(crate::iat::Redirect::Done(_)))
    };
    let isolated = crate::fs::isolate_dir().is_some();
    let own = ACCOUNT.get().is_some();
    let deletes = (isolated || own) && redirect("CredDeleteW", delete_saved as *const () as usize);
    if isolated {
        if !(stays && deletes) {
            trace::fault(
                code::MANIFEST,
                "cannot protect the saved sign-in under RENIUM_ISOLATE_DIR",
            );
        }
        line(format_args!("signin: the saved sign-in cannot be deleted"));
    }
    let reads = redirect("CredReadW", read_saved as *const () as usize);
    if !reads {
        line(format_args!("signin: cannot repeat a read of the sign-in"));
    }
    // Else it would work with another account than it was told, or sign the others in to its own.
    if own && !(reads && deletes && redirect("CredWriteW", write_saved as *const () as usize)) {
        trace::fault(code::MANIFEST, "cannot use an account of its own");
    }
    RENIUM_SIGN_IN_TURN.store(1, Release);
    let _ = GUARDED.set(());
}

/// Block the host main thread until nothing can delete the saved sign-in.
pub fn enter() {
    GUARDED.wait();
}

/// Once Studio starts a login it may exchange the only copy of the saved
/// sign-in. A close can prevent that exchange or wait for its reply.
fn begin_login(retry: Option<u64>) -> bool {
    let mut s = RETRY.0.lock().unwrap();
    if s.closing || retry.is_some_and(|epoch| epoch != s.generation) {
        return false;
    }
    s.in_flight = true;
    drop(s);
    *FOUND.lock().unwrap() = expiry().and_then(|key| saved(&key, |_, text| text));
    true
}

/// Run on the pipe worker so the UI thread can still receive Studio's reply.
pub fn shutdown() {
    let mut s = RETRY.0.lock().unwrap();
    s.closing = true;
    if s.in_flight {
        line(format_args!("signin: shutdown waiting for login"));
        let (mut s, _) = RETRY
            .1
            .wait_timeout_while(s, WAIT_LIMIT, |s| s.in_flight)
            .unwrap();
        s.in_flight = false;
    }
}

fn leave(reason: &str) {
    TURN.release();
    if GATE.release() {
        line(format_args!("signin: lock released ({reason})"));
    }
    RETRY.0.lock().unwrap().in_flight = false;
    RETRY.1.notify_all();
}

/// Point the host's read-only `slot` at `hook`; it must hold `function`, which this returns.
fn hook(base: usize, name: &str, slot: u32, function: u32, hook: usize) -> usize {
    let slot = (base + slot as usize) as *mut usize;
    // SAFETY: aligned pointer slot inside the mapped host image, verified by manifest.
    let held = unsafe { slot.read_volatile() };
    if held != base + function as usize {
        trace::fault(
            code::MANIFEST,
            &format!(
                "{name} slot holds {:#x}, manifest expects {function:#x}",
                held.wrapping_sub(base),
            ),
        );
    }
    let mut old = 0;
    // SAFETY: one 8-byte `.rdata` slot; original page protection is restored immediately.
    unsafe {
        if VirtualProtect(slot as _, 8, PAGE_READWRITE, &mut old) == 0 {
            trace::fault(
                code::MANIFEST,
                &format!("VirtualProtect on {name} slot failed"),
            );
        }
        slot.write_volatile(hook);
        VirtualProtect(slot as _, 8, old, &mut old);
    }
    held
}

pub fn install(base: usize, rules: &Rules) {
    if rules.give_up_fn != 0 {
        let mut jmp = [0xff, 0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        jmp[6..].copy_from_slice(&(give_up as *const () as usize).to_le_bytes());
        // SAFETY: the entry of a function that `give_up` stands in for.
        unsafe { crate::net::patch_code(base + rules.give_up_fn as usize, &jmp) };
    }
    if rules.login_slot == 0 {
        return;
    }
    let login = login_hook as *const () as usize;
    let login = hook(base, "login", rules.login_slot, rules.login_fn, login);
    LOGIN_GENUINE.store(login, Release);
    REASON_AT.store(rules.reason as usize, Release);
    let reauth = reauth_hook as *const () as usize;
    let reauth = hook(base, "reauth", rules.reauth_slot, rules.reauth_fn, reauth);
    REAUTH_GENUINE.store(reauth, Release);
    // SAFETY: the manifest names the limit's four bytes in the code.
    unsafe {
        crate::net::patch_code(
            base + rules.token_limit as usize,
            &TOKEN_LIMIT_MS.to_le_bytes(),
        )
    };
    let page = [rules.authorize_url, rules.receive_code, rules.await_browser];
    if !page.contains(&0) {
        let _ = PAGE.set(page.map(|rva| base + rva as usize));
    }
    line(format_args!(
        "signin: auth hooks installed (login {:#x})",
        rules.login_slot
    ));
}

/// Studio cannot start, for want of an answer from Roblox: it would wait in a window of its own,
/// which nobody sees. The shell says why.
unsafe extern "C" fn give_up(_: usize, _: usize, why: *const u8) {
    // SAFETY: the engine passes a live `std::string`.
    trace::fault(code::START, &unsafe { string_at(why) });
}

/// The engine's `std::string` at `p`: buffer or pointer, length, capacity.
pub(crate) unsafe fn string_at(p: *const u8) -> String {
    // SAFETY: caller contract.
    unsafe {
        let [_, _, len, capacity] = *p.cast::<[usize; 4]>();
        let text = if capacity >= 16 { *p.cast() } else { p };
        String::from_utf8_lossy(std::slice::from_raw_parts(text, len)).into_owned()
    }
}

/// The callback of a failed token request of the login, which emits `queueOnLoginError`.
unsafe extern "C-unwind" fn reauth_hook(captures: *const u8) {
    let _ours = crate::trace::Ours;
    // SAFETY: the manifest says where the live captures hold the reason.
    let reason = unsafe { string_at(captures.add(REASON_AT.load(Acquire))) };
    let error = reason.rsplit_once(". err ").map_or(&*reason, |(_, e)| e);
    line(format_args!("signin: token request failed: {error}"));
    *REASON.lock().unwrap() = Some(reason);
    let genuine: unsafe extern "C-unwind" fn(*const u8) =
        unsafe { std::mem::transmute(REAUTH_GENUINE.load(Acquire)) };
    // SAFETY: forwards the engine's own call.
    unsafe { genuine(captures) };
    *REASON.lock().unwrap() = None;
}

/// Whether Roblox answered that the sign-in is not valid. `concurrent_request` only says that another
/// computer renews one of the same account at this moment.
fn refused(reason: &str) -> bool {
    !reason.contains("concurrent_request")
        && matches!(
            reason.rsplit_once(". status "),
            Some((_, "400" | "401" | "403"))
        )
}

/// `LoginController::queueOnLoginError`, on which Studio signs the user out. True keeps it from
/// Studio.
pub fn on_login_error(text: &str) -> bool {
    let reason = REASON.lock().unwrap().take();
    let refusal = reason.as_deref().is_some_and(refused);
    match (SAVED.load(Acquire), reason.as_deref()) {
        (true, Some("Empty refresh token")) => return false,
        // Another Studio may just have replaced the sign-in, and saves the new one now.
        (true, _) if refusal && REFUSED.swap(true, AcqRel) => return false,
        (true, _) => retry("login failed"),
        (false, None) if !ANSWERED.load(Acquire) => return false,
        // A login on Roblox's page says nothing about the one that is saved.
        (false, _) => dialog(
            if text.ends_with("invalid state parameter") {
                // An answer to another login, from an old browser tab.
                ""
            } else if refusal {
                "Roblox did not accept this sign-in. Try again."
            } else {
                "Roblox did not answer. Check your internet connection and try again."
            }
            .into(),
        ),
    }
    true
}

unsafe extern "C-unwind" fn login_hook(this_iface: *mut c_void) {
    let _ours = crate::trace::Ours;
    crate::stacks::started();
    LOGIN_IFACE.store(this_iface as usize, Release);
    SAVED.store(true, Release);
    acquire_into_gate("");
    if !begin_login(None) {
        return leave("driver closed");
    }
    let genuine: unsafe extern "C-unwind" fn(*mut c_void) =
        unsafe { std::mem::transmute(LOGIN_GENUINE.load(Acquire)) };
    // SAFETY: forwards to genuine `ILoginController::login`.
    unsafe { genuine(this_iface) };
}

fn retry_worker() {
    loop {
        let epoch = {
            let mut s = RETRY.0.lock().unwrap();
            loop {
                match s.pending {
                    None => s = RETRY.1.wait(s).unwrap(),
                    Some((epoch, due)) => match due.checked_duration_since(Instant::now()) {
                        None => {
                            s.pending = None;
                            break epoch;
                        }
                        Some(rem) => s = RETRY.1.wait_timeout(s, rem).unwrap().0,
                    },
                }
            }
        };
        acquire_into_gate("retry ");
        if RETRY.0.lock().unwrap().generation != epoch {
            leave("retry skipped");
            continue;
        }
        if let Err(e) = crate::qt::on_main(move || {
            if !begin_login(Some(epoch)) {
                leave("retry superseded");
                return;
            }
            line(format_args!("signin: retrying startup login (#{epoch})"));
            send(0, Message::LoginWaiting(LoginWait::Trying));
            SAVED.store(true, Release);
            let f: unsafe extern "C-unwind" fn(*mut c_void) =
                unsafe { std::mem::transmute(LOGIN_GENUINE.load(Acquire)) };
            // SAFETY: live `ILoginController` captured on the Qt main thread.
            unsafe { f(LOGIN_IFACE.load(Acquire) as *mut c_void) };
        }) {
            line(format_args!("signin: startup retry post failed: {e}"));
            leave("retry post failed");
        }
    }
}

/// Only a check of the signed-in user counts. A place or one of its versions can be private.
pub fn user_answer(url: &[u8], status: u32) {
    let path = url.split(|&b| b == b'?').next().unwrap_or_default();
    if status == 429 && path == b"https://apis.roblox.com/auth-token-service/v1/login/create" {
        let body = br#"{"loginDevice":{"limit":true}}"#;
        send(0, Message::CloudResponse { status: 429, body });
    }
    if !SAVED.load(Acquire) {
        return;
    }
    if path == b"https://users.roblox.com/v1/users/authenticated"
        || path == b"https://apis.roblox.com/oauth/v1/userinfo"
    {
        USER_REJECTED.store(status == 401, Release);
    }
}

fn rejected() -> bool {
    REFUSED.load(Acquire) || USER_REJECTED.load(Acquire)
}

/// Roblox said who the user is: the sign-in is renewed and saved, and the next engine may use it.
pub fn known() {
    USER_REJECTED.store(false, Release);
    leave("user known");
}

/// Studio's start hasn't come to the sign-in yet.
pub fn ahead() -> bool {
    LOGIN_GENUINE.load(Acquire) != 0 && LOGIN_IFACE.load(Acquire) == 0 && !crate::qt::test_process()
}

/// Filter `RBX::Studio::UserContextController::userContextFailedToInitialize`; returns `true` to swallow.
pub fn on_user_context_failed() -> bool {
    if LOGIN_GENUINE.load(Acquire) == 0 || LOGIN_IFACE.load(Acquire) == 0 {
        return false;
    }
    retry("userinfo failed");
    true
}

/// Start the login again after a pause, longer each time.
fn retry(why: &str) {
    if USER_REJECTED.load(Acquire) {
        return requested(false);
    }
    leave("transient backoff");
    let now = Instant::now();
    let mut s = RETRY.0.lock().unwrap();
    if s.closing {
        return;
    }
    if s.last_failure
        .is_some_and(|t| now.saturating_duration_since(t) >= BACKOFF_RESET)
    {
        s.attempt = 0;
    }
    s.last_failure = Some(now);
    if s.attempt == 1 {
        run_out();
    }
    let secs = BACKOFF_SECS[s.attempt.min(BACKOFF_SECS.len() - 1)];
    s.attempt = s.attempt.saturating_add(1);
    s.generation += 1;
    let epoch = s.generation;
    s.pending = Some((epoch, now + Duration::from_secs(secs)));
    RETRY.1.notify_all();
    drop(s);
    WORKER.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("renium-auth-retry".into())
            .spawn(retry_worker);
    });
    line(format_args!(
        "signin: scheduled startup retry #{epoch} in {secs}s ({why})"
    ));
    WAITING.store(true, Release);
    send(0, Message::LoginWaiting(LoginWait::Paused));
}

/// The user does not want to wait for the next try.
fn retry_now() {
    if let Some((_, due)) = &mut RETRY.0.lock().unwrap().pending {
        *due = Instant::now();
    }
    RETRY.1.notify_all();
}

pub fn cancel_retry(reason: &str) {
    let had = {
        let mut s = RETRY.0.lock().unwrap();
        s.generation += 1;
        s.attempt = 0;
        s.last_failure = None;
        s.pending.take().is_some()
    };
    RETRY.1.notify_all();
    if had {
        line(format_args!("signin: retry cancelled ({reason})"));
    }
    REFUSED.store(false, Release);
    USER_REJECTED.store(false, Release);
    if WAITING.swap(false, AcqRel) {
        send(0, Message::LoginWaiting(LoginWait::Over));
    }
}

fn finish(reason: &str) {
    crate::stacks::started();
    SAVED.store(false, Release);
    cancel_retry(reason);
    leave(reason);
}

fn send(request: u64, message: Message<'_>) {
    let _ = crate::worker::send(&renium_ipc::Frame {
        request,
        document: 0,
        revision: 0,
        message,
    });
}

/// Whether this process showed a login page.
pub fn asked() -> bool {
    ASKED.load(Relaxed)
}

pub fn signed_out() -> bool {
    SIGNED_OUT.load(Acquire)
}

/// The engine wants a login page: at startup without an account, or to add one. It also does when
/// Roblox doesn't know the saved cookie any more, as after a renewal by another Studio at the same
/// moment. Then the next login finds the new one, or else renews it.
pub fn wanted(adding: bool) {
    let attempt = RETRY.0.lock().unwrap().attempt;
    if !adding && !rejected() && SAVED.load(Acquire) && attempt < 2 && lasts() > Some(0) {
        if attempt == 1 {
            run_out();
        }
        return retry("login page with a saved session");
    }
    requested(adding);
}

fn requested(adding: bool) {
    let ended = !adding && rejected();
    finish("login page");
    line(format_args!(
        "signin: login page requested, adding={adding} ended={ended}"
    ));
    ASKED.store(true, Relaxed);
    ADDING.store(adding, Release);
    if !adding {
        SIGNED_OUT.store(true, Release);
        crate::luau::forget_open();
    }
    ANSWERED.store(false, Release);
    send(0, Message::LoginRequested { ended });
}

/// A dialog of Studio about the login. Before an answer it only offers the browser.
pub fn dialog(text: String) {
    if text.is_empty() && !ANSWERED.load(Acquire) {
        return wanted(false);
    }
    finish("login error");
    line(format_args!("signin: failed: {text}"));
    ANSWERED.store(false, Release);
    send(0, Message::LoginFailed(&text));
}

/// The standalone session of a signed-in user started.
pub fn signed_in() {
    // The shell may wait since an engine before this one.
    WAITING.store(true, Release);
    crate::processes::over();
    finish("standalone");
    if SIGNED_OUT.swap(false, AcqRel) {
        send(0, Message::LoginReady);
    }
}

/// Run `work` on the Qt main thread with the page functions and the `LoginController`.
fn with_controller(request: u64, work: impl FnOnce([usize; 3], *mut c_void) + Send + 'static) {
    let sent = crate::qt::on_main(move || {
        let iface = LOGIN_IFACE.load(Acquire);
        let Some(page) = PAGE.get().filter(|_| iface != 0) else {
            return crate::luau::fail(request, "Studio is not ready to sign in.");
        };
        // SAFETY: a live `ILoginController` base with MSVC RTTI: the complete object locator is the pointer
        // before its vtable, and holds the vtable's offset in the object at 4.
        let offset = unsafe { *(*(*(iface as *const *const usize)).sub(1) as *const u32).add(1) };
        work(*page, (iface - offset as usize) as _);
    });
    if let Err(e) = sent {
        crate::luau::fail(request, &e);
    }
}

/// The page the engine opens for its own login. Each call starts a new login, whose `state` the
/// answer must hold.
fn authorize_url(function: usize, controller: *mut c_void) -> String {
    let f: unsafe extern "C-unwind" fn(*mut c_void, *mut [usize; 4]) =
        unsafe { std::mem::transmute(function) };
    let mut string = [0usize; 4];
    // SAFETY: returns a `std::string` of the engine. Its few hundred bytes stay allocated: only
    // the engine's own allocator may free them.
    unsafe {
        f(controller, &mut string);
        string_at(string.as_ptr().cast())
    }
}

/// Start a login of the engine and open its page.
pub fn open(request: u64, action: LoginAction) {
    match action {
        LoginAction::Again => return retry_now(),
        LoginAction::Choose => return requested(false),
        _ => {}
    }
    with_controller(request, move |page, controller| {
        ANSWERED.store(false, Release);
        let url = authorize_url(page[0], controller);
        if action == LoginAction::Page {
            return send(request, Message::LoginUrl(Secret(&url)));
        }
        let listen: unsafe extern "C-unwind" fn(*mut c_void) =
            unsafe { std::mem::transmute(page[2]) };
        // SAFETY: a `void` member without arguments, on the thread Studio calls it on.
        unsafe { listen(controller) };
        crate::launch::browse(&if action == LoginAction::SignUp {
            // LoginController's openSignUpInExternalBrowser, which only runs as an engine task.
            let back =
                percent_encoding::utf8_percent_encode(&url, percent_encoding::NON_ALPHANUMERIC);
            format!("https://www.roblox.com/account/signupredir?returnUrl={back}")
        } else {
            url
        });
    });
}

/// The user's browser handed Roblox's answer to the engine, which signs in with it now.
pub fn answered() {
    line(format_args!("signin: the browser's answer arrived"));
    ANSWERED.store(true, Release);
    send(0, Message::LoginAnswered);
}

/// Hand Roblox's answer to the engine, as Studio's embedded login page did.
pub fn answer(request: u64, url: String) {
    with_controller(request, move |page, controller| {
        if !begin_login(None) {
            return;
        }
        ANSWERED.store(true, Release);
        let f: unsafe extern "C-unwind" fn(*mut c_void, *const (*const u8, usize), bool) =
            unsafe { std::mem::transmute(page[1]) };
        // SAFETY: takes a `std::string_view` it copies from.
        unsafe { f(controller, &(url.as_ptr(), url.len()), ADDING.load(Acquire)) };
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command, Stdio};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const HELPER_NAME: &str = "RENIUM_SIGNIN_TEST_MUTEX";
    static LOGIN: Mutex<()> = Mutex::new(());

    fn spawn_holder(mutex_name: &str) -> (Child, BufReader<std::process::ChildStdout>) {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "signin::tests::child_holder", "--nocapture"])
            .env(HELPER_NAME, mutex_name)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        loop {
            line.clear();
            let n = reader.read_line(&mut line).unwrap();
            assert!(n > 0, "helper exited before printing ACQUIRED");
            if line.trim() == "ACQUIRED" {
                break;
            }
        }
        (child, reader)
    }

    #[test]
    fn only_robloxs_refusal_ends_a_saved_sign_in() {
        let _login = LOGIN.lock().unwrap();
        const WHO: &[u8] = b"https://users.roblox.com/v1/users/authenticated";
        SAVED.store(true, Release);
        user_answer(
            b"https://users.roblox.com/v1/users/authenticated/country-code",
            401,
        );
        assert!(!rejected());
        user_answer(WHO, 401);
        assert!(rejected());
        user_answer(WHO, 200);
        assert!(!rejected());
        user_answer(b"https://apis.roblox.com/oauth/v1/userinfo", 401);
        retry("userinfo failed");
        assert!(SIGNED_OUT.swap(false, AcqRel));
        assert!(ASKED.swap(false, AcqRel));
        assert!(RETRY.0.lock().unwrap().pending.is_none());
        let kept = |saved, reason: Option<&str>| {
            SAVED.store(saved, Release);
            *REASON.lock().unwrap() = reason.map(str::to_owned);
            on_login_error("Failed to acquire access token")
        };
        let refusal = r#"Token request failed {"error":"invalid_grant"}. err 0. status 400"#;
        for reason in [
            "Token request failed Request timed out. err 5. status -1",
            "Token request failed . err 0. status 503",
            "Token request failed . err 0. status 429",
            "Empty TokenHttpRequest response",
            "Request has been stopped",
            r#"Token request failed {"error":"concurrent_request"}. err 0. status 400"#,
            // Once: another Studio may have replaced it.
            refusal,
        ] {
            assert!(kept(true, Some(reason)), "{reason}");
        }
        // The login's own limit ran out.
        assert!(kept(true, None));
        assert!(!kept(true, Some(refusal)));
        assert!(!kept(true, Some("Empty refresh token")));
        // A login on Roblox's page never ends the one that is saved; its other errors are Studio's.
        assert!(kept(false, Some(refusal)));
        assert!(!kept(false, None));
        // An answer from an old browser tab neither.
        ANSWERED.store(true, Release);
        assert!(kept(false, None));
        finish("test");
    }

    #[test]
    fn shutdown_waits_for_the_login_in_flight_and_prevents_another() {
        let _login = LOGIN.lock().unwrap();
        assert!(begin_login(None));
        let worker = std::thread::spawn(shutdown);
        let started = Instant::now();
        while !RETRY.0.lock().unwrap().closing {
            assert!(started.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!worker.is_finished());
        assert!(!begin_login(None));
        known();
        worker.join().unwrap();
        RETRY.0.lock().unwrap().closing = false;
    }

    #[test]
    fn child_holder() {
        let Ok(name) = std::env::var(HELPER_NAME) else {
            return;
        };
        let (gate, outcome) = Gate::acquire(&name, Duration::from_secs(5));
        assert!(matches!(outcome, Outcome::Acquired | Outcome::Abandoned));
        println!("ACQUIRED");
        std::io::stdout().flush().unwrap();
        let mut buf = String::new();
        let _ = std::io::stdin().read_line(&mut buf);
        // Release from a different thread to prove cross-thread release.
        std::thread::spawn(move || {
            assert!(gate.release());
        })
        .join()
        .unwrap();
        println!("RELEASED");
        std::io::stdout().flush().unwrap();
        // Stay alive until the parent confirms Outcome::Acquired so process exit
        // cannot turn a clean ReleaseMutex into WAIT_ABANDONED under load.
        let _ = std::io::stdin().read_line(&mut buf);
    }

    #[test]
    fn reporting_a_wait_does_not_yield_our_turn() {
        let name = format!("Local\\ReniumWaitTest_{}", std::process::id());
        let (holder, result) = Gate::acquire(&name, Duration::from_secs(3));
        assert_eq!(result, Outcome::Acquired);
        let (_, outcome) = Gate::waiting(&name, WAIT_LIMIT, |wait| {
            if wait == LoginWait::Turn {
                assert!(holder.release());
                std::thread::sleep(Duration::from_millis(100));
                let (_, later) = Gate::acquire(&name, Duration::from_millis(250));
                assert_eq!(later, Outcome::TimedOut, "a later arrival got ahead");
            }
        });
        assert_eq!(outcome, Outcome::Acquired);
    }

    #[test]
    fn cross_process_serialization_timeout_and_crash_recovery() {
        let name = format!("Local\\ReniumSignInTest_{}", std::process::id());

        // 1. Holder process acquires the named mutex; a second acquirer hits bounded timeout.
        let (mut holder_a, mut out_a) = spawn_holder(&name);
        let t0 = Instant::now();
        let (timed, outcome) = Gate::acquire(&name, Duration::from_millis(200));
        assert_eq!(outcome, Outcome::TimedOut);
        assert!(t0.elapsed() >= Duration::from_millis(150));
        assert!(!timed.release());

        // 2. Second acquirer blocks until Holder A releases, then gets Outcome::Acquired.
        let name_b = name.clone();
        let (waiter_tx, waiter_rx) = mpsc::sync_channel(1);
        let waiter = std::thread::spawn(move || {
            let (gate, outcome) = Gate::acquire(&name_b, Duration::from_secs(5));
            let _ = waiter_tx.send(outcome);
            assert!(gate.release());
        });
        assert!(
            waiter_rx.recv_timeout(Duration::from_millis(150)).is_err(),
            "second acquirer entered while Holder A still held the mutex"
        );
        writeln!(holder_a.stdin.as_mut().unwrap()).unwrap();
        holder_a.stdin.as_mut().unwrap().flush().unwrap();
        let mut released = String::new();
        loop {
            released.clear();
            let n = out_a.read_line(&mut released).unwrap();
            assert!(n > 0);
            if released.trim() == "RELEASED" {
                break;
            }
        }
        assert_eq!(
            waiter_rx.recv_timeout(Duration::from_secs(3)).unwrap(),
            Outcome::Acquired
        );
        waiter.join().unwrap();
        drop(holder_a.stdin.take());
        assert!(holder_a.wait().unwrap().success());

        // 3. Killing the holder (TerminateProcess) immediately unblocks the next acquirer
        //    with Outcome::Abandoned (no stale lock).
        let (mut holder_c, _out_c) = spawn_holder(&name);
        let name_c = name.clone();
        let (crash_tx, crash_rx) = mpsc::sync_channel(1);
        let waiter_c = std::thread::spawn(move || {
            let (gate, outcome) = Gate::acquire(&name_c, Duration::from_secs(5));
            let _ = crash_tx.send(outcome);
            assert!(gate.release());
        });
        assert!(
            crash_rx.recv_timeout(Duration::from_millis(150)).is_err(),
            "waiter entered before Holder C was killed"
        );
        holder_c.kill().unwrap();
        let _ = holder_c.wait();
        assert_eq!(
            crash_rx.recv_timeout(Duration::from_secs(3)).unwrap(),
            Outcome::Abandoned
        );
        waiter_c.join().unwrap();
    }
}
