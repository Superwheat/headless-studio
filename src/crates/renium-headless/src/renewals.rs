//! A Studio that starts exchanges a saved sign-in that has run out, after 15 minutes, for a new one.
//! Roblox takes each only once, so a Studio that ended between the question and the saving left
//! everybody who shares the sign-in signed out. Its question comes here instead (net.rs of the
//! backend). This program starts itself once more for it, outside of its own life and the engine's:
//! that process asks Roblox, puts the answer into a file and the new sign-in where Studio keeps it,
//! and only then hands it on. Whoever comes with a used one all the same gets the answer from the
//! file. Under Wine that also covers a computer that ends while Wine has not written its registry
//! yet, which it does every 30 s.
use crate::first_answers::{Handle, set, text, wide};
use crate::listen;
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Error, Read, Result, Write};
use std::net::{TcpListener, TcpStream};
use std::os::windows::{ffi::OsStringExt, process::CommandExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr::{null, null_mut};
use std::slice::from_raw_parts;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{OnceLock, mpsc::channel};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Networking::WinHttp::*;
use windows_sys::Win32::Security::Credentials::*;
use windows_sys::Win32::Security::Cryptography::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Shell::GetUserProfileDirectoryW;

/// The first argument of the process that asks.
pub const ARGUMENT: &str = "--renew-sign-in";
const ROBLOX: &str = "https://apis.roblox.com/oauth/v1/token";
/// Studio saves the sign-in of each user under this name with the user's number.
const SAVED: &str = "https://www.roblox.com:RobloxStudioAuthoauth2RefreshToken";
/// Studio holds it while it renews.
const TURN: &str = "www.roblox.com-RefreshingAccessTokenMutex-Studio";
/// Studio waits 20 s for the answer (`TOKEN_LIMIT_MS` of signin.rs).
const PATIENCE: Duration = Duration::from_secs(18);
/// Milliseconds an answer may take. The next sign-in is in it, and lost where nobody waits for it.
const ANSWER: i32 = 120_000;
/// Milliseconds a new connection may take, and each answer until it can be used. Some to Roblox get
/// none, and then the next one does. Windows waits twice for the greeting.
const CONNECT: [(i32, i32); 7] = [
    (1000, 3000),
    (1000, 3000),
    (1000, 6000),
    (2000, 6000),
    (2000, 6000),
    (3000, 6000),
    (5000, 6000),
];
/// What Studio needs at least when it is to ask by itself.
const DIRECT: Duration = Duration::from_secs(10);
/// The status that Studio gets while Roblox has not answered.
const NONE: u16 = 503;
/// Answers that stay of each account. Not all Studios may have seen the newest yet.
const KEPT: usize = 4;
/// Studio renews when less than 60 s are left.
const ENOUGH: u64 = 120;

#[derive(Serialize, Deserialize)]
struct Question {
    /// All that Studio sends along, a line each.
    headers: String,
    body: String,
    /// Studio reaches Roblox, and this program did not when it was asked last.
    studio: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Answer {
    status: u16,
    /// The cookies it sets, for Studio to take. Roblox set none in December 2026.
    headers: String,
    body: String,
}

#[derive(Serialize, Deserialize)]
struct Kept {
    /// The user's number. None in a file from a Rodium that knew one account.
    #[serde(default)]
    user: String,
    /// The sign-in it used up.
    used: String,
    /// Seconds since 1970.
    at: u64,
    answer: Answer,
}

/// Where the engine sends its renewals.
pub fn address() -> Option<String> {
    static ADDRESS: OnceLock<Option<String>> = OnceLock::new();
    ADDRESS.get_or_init(|| serve().ok()).clone()
}

fn serve() -> Result<String> {
    let door = TcpListener::bind(("127.0.0.1", 0))?;
    let path = format!("/{}", listen::token()?);
    let address = format!("http://{}{path}", door.local_addr()?);
    static FAILED: AtomicBool = AtomicBool::new(false);
    thread::spawn(move || {
        for line in door.incoming().flatten() {
            let path = path.clone();
            thread::spawn(move || {
                let mut asked = question(&line, &path)?;
                asked.studio &= FAILED.load(Relaxed);
                let answer = elsewhere(asked);
                FAILED.store(answer.status == NONE, Relaxed);
                (&line).write_all(&told(&answer)).ok()
            });
        }
    });
    Ok(address)
}

/// In one piece: the second of two waits some 50 ms until the engine confirms the first.
fn told(answer: &Answer) -> Vec<u8> {
    let Answer {
        status,
        headers,
        body,
    } = answer;
    format!(
        "HTTP/1.1 {status} \r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn question(line: &TcpStream, path: &str) -> Option<Question> {
    line.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut from = BufReader::new(line);
    let mut next = || {
        let mut text = String::new();
        from.read_line(&mut text).ok().map(|_| text)
    };
    let first = next()?;
    let studio = match first.split(' ').nth(1)?.strip_prefix(path)? {
        "" => false,
        "?works" => true,
        _ => return None,
    };
    let (mut headers, mut length) = (String::new(), 0);
    loop {
        let text = next()?;
        let Some((name, value)) = text.split_once(':') else {
            break;
        };
        match &*name.to_ascii_lowercase() {
            "content-length" => length = value.trim().parse().ok()?,
            "host" | "connection" | "accept-encoding" | "expect" => {}
            _ => headers += &text,
        }
    }
    let mut body = String::new();
    from.take(length).read_to_string(&mut body).ok()?;
    (body.len() as u64 == length).then_some(Question {
        headers,
        body,
        studio,
    })
}

/// Ask in a process that goes on when this one and the engine end.
fn elsewhere(asked: Question) -> Answer {
    let (tell, answer) = channel();
    thread::spawn(move || {
        let told = match start() {
            Ok(mut child) => (|| {
                serde_json::to_writer(child.stdin.take()?, &asked).ok()?;
                serde_json::from_reader(child.stdout.take()?).ok()
            })(),
            // Here nothing could end a question that hangs, and it would hold everybody up.
            Err(_) => Some(direct(ROBLOX)),
        };
        tell.send(told)
    });
    // Studio asks again after this. What Roblox says until then is in the file.
    let none = || Answer {
        status: NONE,
        ..Default::default()
    };
    let told = answer.recv_timeout(PATIENCE).ok().flatten();
    told.unwrap_or_else(none)
}

fn start() -> Result<std::process::Child> {
    let exe = std::env::current_exe()?;
    let start = |flags| {
        Command::new(&exe)
            .arg(ARGUMENT)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .current_dir(folder()?)
            .creation_flags(DETACHED_PROCESS | flags)
            .spawn()
    };
    // Who runs this program may end all it started together with it, unless the job allows this.
    start(CREATE_BREAKAWAY_FROM_JOB).or_else(|_| start(0))
}

/// The whole of the process that asks. The first one only starts it and ends: who ends a program
/// with all it started, as `taskkill /T` does, then finds no way from the one to the other.
pub fn run() {
    if std::env::args().nth(2).is_none() {
        let again = std::env::current_exe().and_then(|exe| {
            Command::new(exe)
                .args([ARGUMENT, "alone"])
                .creation_flags(DETACHED_PROCESS)
                .spawn()
        });
        if again.is_ok() {
            return;
        }
    }
    // WinHTTP does not keep to its limits under Wine, and nobody else can renew meanwhile.
    thread::spawn(|| {
        thread::sleep(PATIENCE * 2 + Duration::from_millis(ANSWER as u64));
        std::process::exit(1)
    });
    let answer = serde_json::from_reader(std::io::stdin())
        .ok()
        .and_then(here);
    let mut out = std::io::stdout();
    let _ = serde_json::to_writer(&mut out, &answer);
    let _ = out.flush();
}

fn here(asked: Question) -> Option<Answer> {
    // It has begun to wait before this process was there.
    let end = Instant::now() + PATIENCE - Duration::from_secs(1);
    holding_turn(|| renew(&folder().ok()?, SAVED, ROBLOX, asked, end).ok()?)
}

/// Beside the saved sign-in, which the user's other programs share whatever folders they were given.
fn folder() -> Result<PathBuf> {
    let mut token = null_mut();
    let mut path = [0u16; 1024];
    let mut size = path.len() as u32;
    // SAFETY: a buffer of the length that `size` says; the token is closed once.
    let found = unsafe {
        if OpenProcessToken(GetCurrentProcess(), 8, &mut token) == 0 {
            return Err(Error::last_os_error());
        }
        let found = GetUserProfileDirectoryW(token, path.as_mut_ptr(), &mut size);
        CloseHandle(token);
        found
    };
    if found == 0 {
        return Err(Error::last_os_error());
    }
    let end = path.iter().position(|c| *c == 0).unwrap_or(0);
    let user = PathBuf::from(std::ffi::OsString::from_wide(&path[..end]));
    let folder = user.join(r"AppData\Local\ReniumStudio\sign-in");
    fs::create_dir_all(&folder)?;
    Ok(folder)
}

/// The engine that asked holds Studio's lock. When it ends before `work` is through, no other
/// Studio may come with the used sign-in, so this process takes the lock over.
fn holding_turn<T>(work: impl FnOnce() -> T) -> T {
    // SAFETY: a new event, and a mutex by its name, both closed when nobody waits for them any more.
    unsafe {
        let over = CreateEventW(null(), 1, 0, null()) as usize;
        let done = thread::scope(|s| {
            s.spawn(move || {
                let turn = CreateMutexW(null(), 0, wide(TURN).as_ptr());
                let either = [over as HANDLE, turn];
                let got = WaitForMultipleObjects(2, either.as_ptr(), 0, INFINITE);
                if got == WAIT_OBJECT_0 + 1 || got == WAIT_ABANDONED_0 + 1 {
                    WaitForSingleObject(over as HANDLE, INFINITE);
                    ReleaseMutex(turn);
                }
                CloseHandle(turn);
            });
            // Also when `work` panics: the scope waits for the other thread before that goes on.
            struct Over(usize);
            impl Drop for Over {
                fn drop(&mut self) {
                    // SAFETY: the event, which is closed after the scope.
                    unsafe { SetEvent(self.0 as HANDLE) };
                }
            }
            let _over = Over(over);
            work()
        });
        CloseHandle(over as HANDLE);
        done
    }
}

/// The sign-in that a question uses up, as it stands there.
fn used(body: &str) -> Option<&str> {
    let mut parts = body.split('&');
    parts.find_map(|part| part.strip_prefix("refresh_token="))
}

/// None while Roblox has not answered.
fn renew(
    dir: &Path,
    saved: &str,
    url: &str,
    asked: Question,
    end: Instant,
) -> Result<Option<Answer>> {
    let Question {
        headers,
        mut body,
        studio,
    } = asked;
    // Studio's lock ends at the user's session, and the sign-in does not.
    let lock = File::create(dir.join("lock"))?;
    crate::lock_until(&lock, end)?;
    let file = dir.join("answers");
    let mut all = kept(&file).unwrap_or_default();
    let now = || {
        SystemTime::UNIX_EPOCH
            .elapsed()
            .unwrap_or_default()
            .as_secs()
    };
    let first = used(&body).map(decoded);
    // Each answer has the next sign-in, which may be used up as well.
    for _ in 0..all.len() {
        let old = used(&body).unwrap_or_default().to_owned();
        let Some(i) = all.iter().rposition(|k| k.used == decoded(&old)) else {
            break;
        };
        let k = &all[i];
        let mut told: Value = serde_json::from_str(&k.answer.body)?;
        let Some(next) = told["refresh_token"].as_str().map(str::to_owned) else {
            break;
        };
        let left = told["expires_in"].as_u64().unwrap_or(0);
        let left = left.saturating_sub(now().saturating_sub(k.at));
        if left > ENOUGH {
            told["expires_in"] = left.into();
            let answer = Answer {
                body: told.to_string(),
                ..k.answer.clone()
            };
            if k.used == next {
                all.remove(i);
                let _ = keep(&file, &all);
            }
            save(saved, &[first.as_deref().unwrap_or_default()], Some(&next));
            return Ok(Some(answer));
        }
        body = body.replacen(
            &old,
            &utf8_percent_encode(&next, NON_ALPHANUMERIC).to_string(),
            1,
        );
    }
    // Windows can name a proxy that is not there any more.
    let ways = [
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
        WINHTTP_ACCESS_TYPE_NO_PROXY,
    ];
    let (mut tries, mut no_line) = (0, false);
    loop {
        let began = Instant::now();
        let times = CONNECT[tries.min(CONNECT.len() - 1)];
        let answer = match ask(url, &headers, &body, times, ways[tries % 2], end) {
            Ok(answer) => answer,
            Err(Fault::Sent) => return Ok(None),
            Err(fault) => {
                tries += 1;
                no_line |= fault == Fault::Line;
                // Studio may know a way out of this computer that this program does not, or be allowed
                // what this program is not. But it waits only 20 s for the answer, and one that comes
                // later is lost. So it asks by itself early, or not at all.
                let early = Instant::now() + DIRECT < end;
                if tries == ways.len() && early && (studio || !no_line) {
                    return Ok(Some(direct(url)));
                }
                // Without any line it fails at once.
                let pause = match no_line || tries > ways.len() {
                    true => Duration::from_millis(times.0 as u64).saturating_sub(began.elapsed()),
                    false => Duration::ZERO,
                };
                if Instant::now() + pause >= end {
                    return Ok(None);
                }
                thread::sleep(pause);
                continue;
            }
        };
        if answer.status == 200 {
            let told: Value = serde_json::from_str(&answer.body).unwrap_or_default();
            if let Some(old) = used(&body).map(decoded)
                && let Some(next) = told["refresh_token"].as_str()
            {
                let first = first.as_deref().unwrap_or_default();
                let user = save(saved, &[&old, first], None).unwrap_or_default();
                let kept = |used: &str| Kept {
                    user: user.clone(),
                    used: used.into(),
                    at: now(),
                    answer: answer.clone(),
                };
                all.push(kept(&old));
                // Studio waits no longer, and comes with the new one next, which it finds in its place.
                // That one gets this answer, once: it would never be signed in if all answers took so long.
                if Instant::now() > end {
                    all.push(kept(next));
                }
                drop_old(&mut all, &user);
                let _ = keep(&file, &all);
                save(saved, &[&old, first], Some(next));
            }
            return Ok(Some(answer));
        }
        // Studio signs out where Roblox refuses the sign-in. A proxy that lets nobody pass can answer
        // with the same numbers, but with a page of its own.
        if matches!(answer.status, 400 | 401 | 403)
            && serde_json::from_str::<Value>(&answer.body).is_err()
        {
            return Ok(Some(Answer {
                status: 502,
                ..Default::default()
            }));
        }
        // Another computer renews a sign-in of this account just now.
        let busy = answer.status == 429 || answer.body.contains("concurrent_request");
        let pause = Duration::from_secs(2);
        if !busy || Instant::now() + pause > end {
            return Ok(Some(answer));
        }
        thread::sleep(pause);
    }
}

/// Studio asks by itself. The hook in net.rs lets this address through, and Roblox takes no notice of
/// what is added.
fn direct(url: &str) -> Answer {
    Answer {
        status: 307,
        headers: format!("Location: {url}?direct\r\n"),
        ..Default::default()
    }
}

/// One account's answers never push out those of another, whose Studios may have rested for hours.
fn drop_old(all: &mut Vec<Kept>, user: &str) {
    let same = |k: &Kept| k.user == user || k.user.is_empty();
    let mut more = all.iter().filter(|k| same(k)).count();
    all.retain(|k| {
        let goes = same(k) && more > KEPT;
        more -= usize::from(goes);
        !goes
    });
}

/// Put `new` in the place of one of the `old` where Studio saved it. Returns the number of the user
/// whose that is.
fn save(saved: &str, old: &[&str], new: Option<&str>) -> Option<String> {
    let (mut count, mut found, mut user) = (0, null_mut(), None);
    // SAFETY: a text that ends in a zero; what is found is read before it is freed.
    unsafe {
        let all = wide(&format!("{saved}*"));
        if CredEnumerateW(all.as_ptr(), 0, &mut count, &mut found) == 0 {
            return None;
        }
        for one in from_raw_parts(found, count as usize) {
            let one = &mut **one;
            let size = one.CredentialBlobSize as usize;
            if size == 0 {
                continue;
            }
            let is = from_raw_parts(one.CredentialBlob, size);
            if !old.iter().any(|old| old.as_bytes() == is) {
                continue;
            }
            let name = text(one.TargetName);
            user = name.get(saved.len()..).map(str::to_owned);
            if let Some(new) = new {
                one.CredentialBlob = new.as_ptr().cast_mut();
                one.CredentialBlobSize = new.len() as u32;
                CredWriteW(one, 0);
            }
        }
        CredFree(found.cast());
    }
    user
}

/// Windows encrypts the file for this user, as it does the saved sign-in.
fn sealed(data: &[u8], open: bool) -> Option<Vec<u8>> {
    let blob = |data: &[u8]| CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr().cast_mut(),
    };
    let (from, mut to) = (blob(data), blob(&[]));
    let (none, flags) = (null(), CRYPTPROTECT_UI_FORBIDDEN);
    // SAFETY: both only read `from`, and allocate what `to` names.
    unsafe {
        let ok = if open {
            CryptUnprotectData(&from, null_mut(), none, null(), null(), flags, &mut to)
        } else {
            CryptProtectData(&from, null(), none, null(), null(), flags, &mut to)
        };
        (ok != 0).then(|| {
            let data = from_raw_parts(to.pbData, to.cbData as usize).to_vec();
            LocalFree(to.pbData.cast());
            data
        })
    }
}

fn kept(file: &Path) -> Option<Vec<Kept>> {
    serde_json::from_slice(&sealed(&fs::read(file).ok()?, true)?).ok()
}

fn keep(file: &Path, all: &[Kept]) -> Result<()> {
    let data = sealed(json!(all).to_string().as_bytes(), false).ok_or_else(Error::last_os_error)?;
    listen::put(file, &data)
}

/// Why there is no answer.
#[derive(Debug, PartialEq)]
enum Fault {
    /// Roblox was not reached, as when there is no line.
    Line,
    /// Something else is in the way.
    Way,
    /// Roblox may have the question.
    Sent,
}

/// Nothing goes out after `end`: Studio waits no longer then, and others wait for this program.
fn ask(
    url: &str,
    headers: &str,
    body: &str,
    times: (i32, i32),
    access: u32,
    end: Instant,
) -> std::result::Result<Answer, Fault> {
    let began = Instant::now();
    let left = end.saturating_duration_since(began).as_millis() as i32;
    let [connect, greeting] = [times.0, times.1].map(|ms| ms.min(left).max(1));
    let (secure, rest) = match url.strip_prefix("https://") {
        Some(rest) => (WINHTTP_FLAG_SECURE, rest),
        None => (0, url.strip_prefix("http://").ok_or(Fault::Way)?),
    };
    let (host, path) = rest.split_once('/').ok_or(Fault::Way)?;
    let (name, port) = host.split_once(':').unwrap_or((host, "443"));
    let (host, path) = (wide(name), wide(&format!("/{path}")));
    let port = port.parse().map_err(|_| Fault::Way)?;
    let headers: Vec<u16> = headers.encode_utf16().collect();
    let none = null();
    // SAFETY: each text ends in a zero or has its length beside it, and synchronous WinHTTP is done
    // with every buffer when a call returns. A handle that is null makes the next call fail.
    unsafe {
        let session = Handle(renium_fetch::proxy::session("", name, access));
        // The greeting has the limits of an answer, and Wine takes the longer one.
        WinHttpSetTimeouts(session.0, 3000, connect, 5000, greeting);
        const ANSWERS: [u32; 2] = [
            WINHTTP_OPTION_RECEIVE_TIMEOUT,
            WINHTTP_OPTION_RECEIVE_RESPONSE_TIMEOUT,
        ];
        set(&session, ANSWERS[1], greeting as u32);
        let server = Handle(WinHttpConnect(session.0, host.as_ptr(), port, 0));
        let (verb, path) = (wide("POST"), path.as_ptr());
        let ask = WinHttpOpenRequest(server.0, verb.as_ptr(), path, none, none, null(), secure);
        let ask = Handle(ask);
        let off = WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_REDIRECTS;
        set(&ask, WINHTTP_OPTION_DISABLE_FEATURE, off);
        renium_fetch::proxy::sign_in(ask.0, name);
        let (length, mut n) = (body.len() as u32, 0);
        // First without the body, which has the sign-in: until then nothing is used up.
        let lines = (headers.as_ptr(), headers.len() as u32);
        if WinHttpSendRequest(ask.0, lines.0, lines.1, null(), 0, length, 0) == 0 {
            return Err(match GetLastError() {
                ERROR_WINHTTP_TIMEOUT
                | ERROR_WINHTTP_NAME_NOT_RESOLVED
                | ERROR_WINHTTP_CANNOT_CONNECT
                | ERROR_WINHTTP_CONNECTION_ERROR => Fault::Line,
                // Wine finds fault with TLS when no greeting came.
                _ if began.elapsed().as_millis() as i32 >= greeting => Fault::Line,
                _ => Fault::Way,
            });
        }
        if Instant::now() >= end {
            return Err(Fault::Line);
        }
        for limit in ANSWERS {
            set(&ask, limit, ANSWER as u32);
        }
        if WinHttpWriteData(ask.0, body.as_ptr().cast(), length, &mut n) == 0
            || WinHttpReceiveResponse(ask.0, null_mut()) == 0
        {
            return Err(Fault::Sent);
        }
        let (mut status, mut size) = (0u32, 4);
        let what = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
        let to = (&raw mut status).cast();
        WinHttpQueryHeaders(ask.0, what, none, to, &mut size, null_mut());
        // A proxy that wants a password let nothing through.
        if status == 407 {
            return Err(Fault::Way);
        }
        let mut answer = Answer {
            status: status as u16,
            ..Default::default()
        };
        let (mut line, mut index) = (vec![0u16; 32 << 10], 0);
        loop {
            let (what, mut size) = (WINHTTP_QUERY_SET_COOKIE, size_of_val(&line[..]) as u32);
            let to = line.as_mut_ptr().cast();
            if WinHttpQueryHeaders(ask.0, what, none, to, &mut size, &mut index) == 0 {
                break;
            }
            let cookie = String::from_utf16_lossy(&line[..size as usize / 2]);
            answer.headers += &format!("Set-Cookie: {cookie}\r\n");
        }
        let mut body = Vec::new();
        loop {
            let len = body.len();
            body.resize(len + (16 << 10), 0u8);
            if WinHttpReadData(ask.0, body[len..].as_mut_ptr().cast(), 16 << 10, &mut n) == 0 {
                return Err(Fault::Sent);
            }
            body.truncate(len + n as usize);
            if n == 0 {
                break;
            }
        }
        answer.body = String::from_utf8(body).map_err(|_| Fault::Sent)?;
        Ok(answer)
    }
}

fn decoded(text: &str) -> String {
    percent_decode_str(text).decode_utf8_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// Answers like Roblox: each sign-in works once.
    fn roblox(port: u16, slow: Duration) -> (String, mpsc::Receiver<String>) {
        let door = TcpListener::bind(("127.0.0.1", port)).unwrap();
        let url = format!("http://{}/token", door.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut next = 1;
            for line in door.incoming().flatten() {
                let asked = question(&line, "/token").unwrap();
                assert!(asked.headers.contains("X-Of: Studio\r\n"));
                let old = decoded(used(&asked.body).unwrap());
                tx.send(old.clone()).unwrap();
                thread::sleep(slow);
                let mut answer = Answer {
                    status: 400,
                    headers: String::new(),
                    body: r#"{"error":"invalid_grant"}"#.into(),
                };
                if old == format!("t/{next}") {
                    next += 1;
                    let body = json!({ "refresh_token": format!("t/{next}"), "expires_in": 900 });
                    let headers = format!(
                        "Set-Cookie: A={next}; domain=.roblox.com; secure\r\nSet-Cookie: B=1\r\n"
                    );
                    (answer.status, answer.headers, answer.body) = (200, headers, body.to_string());
                }
                (&line).write_all(&told(&answer)).unwrap();
            }
        });
        (url, rx)
    }

    fn asked(n: u32) -> Question {
        Question {
            headers: "X-Of: Studio\r\nContent-Type: application/x-www-form-urlencoded\r\n".into(),
            body: format!("client_id=7&refresh_token=t%2F{n}&grant_type=refresh_token"),
            studio: false,
        }
    }

    fn token(answer: Option<Answer>) -> String {
        let answer = answer.unwrap();
        assert_eq!(answer.status, 200);
        assert!(
            answer
                .headers
                .contains("domain=.roblox.com; secure\r\nSet-Cookie: B=1\r\n")
        );
        let body: Value = serde_json::from_str(&answer.body).unwrap();
        body["refresh_token"].as_str().unwrap().into()
    }

    const NAME: &str = "renium-test-sign-in";

    fn credential(name: &str, value: Option<&str>) -> Option<String> {
        let name = wide(&format!("{NAME}{name}"));
        let mut found = null_mut();
        // SAFETY: texts that end in a zero, and buffers with their lengths.
        unsafe {
            if let Some(value) = value {
                let mut one: CREDENTIALW = std::mem::zeroed();
                (one.Type, one.Persist) = (CRED_TYPE_GENERIC, CRED_PERSIST_LOCAL_MACHINE);
                one.TargetName = name.as_ptr().cast_mut();
                one.CredentialBlobSize = value.len() as u32;
                one.CredentialBlob = value.as_ptr().cast_mut();
                assert_ne!(CredWriteW(&one, 0), 0);
                return None;
            }
            assert_ne!(
                CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut found),
                0
            );
            let size = (*found).CredentialBlobSize as usize;
            let text = from_raw_parts((*found).CredentialBlob, size).to_vec();
            CredFree(found.cast());
            CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0);
            String::from_utf8(text).ok()
        }
    }

    #[test]
    fn a_used_sign_in_gets_its_answer_again() {
        let dir = tempfile::tempdir().unwrap();
        let (url, seen) = roblox(0, Duration::ZERO);
        let soon = || Instant::now() + Duration::from_secs(5);
        let ask = |n| renew(dir.path(), NAME, &url, asked(n), soon()).unwrap();
        credential("1", Some("t/1"));
        credential("2", Some("another's"));
        assert_eq!(token(ask(1)), "t/2");
        assert_eq!(credential("1", None).unwrap(), "t/2");
        assert_eq!(credential("2", None).unwrap(), "another's");
        assert_eq!(token(ask(1)), "t/2");
        assert_eq!(seen.try_iter().count(), 1);
        // Its answer has run out by the time somebody comes with the used one again.
        let file = dir.path().join("answers");
        let mut all = kept(&file).unwrap();
        all[0].at -= 800;
        keep(&file, &all).unwrap();
        credential("3", Some("t/1"));
        assert_eq!(token(ask(1)), "t/3");
        assert_eq!(credential("3", None).unwrap(), "t/3");
        assert_eq!(token(ask(1)), "t/3");
        assert_eq!(token(ask(2)), "t/3");
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), ["t/2"]);
        assert_eq!(ask(7).unwrap().status, 400);
    }

    #[test]
    fn each_account_keeps_its_own_answers() {
        // As a Rodium that knew one account wrote them.
        let old = json!({"used": "0", "at": 1, "answer": Answer::default()});
        let mut all: Vec<Kept> = serde_json::from_value(json!([old, old])).unwrap();
        for (user, used) in [("7", 1), ("8", 2), ("8", 3), ("8", 4), ("8", 5), ("8", 6)] {
            all.push(Kept {
                user: user.into(),
                used: used.to_string(),
                at: 1,
                answer: Answer::default(),
            });
            drop_old(&mut all, user);
        }
        let used: Vec<_> = all.iter().map(|k| &k.used[..]).collect();
        assert_eq!(used, ["1", "3", "4", "5", "6"]);
    }

    #[test]
    fn an_answer_that_nobody_waited_for_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let (url, seen) = roblox(0, Duration::from_secs(1));
        let end = Instant::now() + Duration::from_secs(12);
        let two = thread::scope(|s| {
            let saved = "renium-test-concurrent";
            let ask = || token(renew(dir.path(), saved, &url, asked(1), end).unwrap());
            [s.spawn(ask), s.spawn(ask)].map(|t| t.join().unwrap())
        });
        assert_eq!(two, ["t/2", "t/2"]);
        assert_eq!(seen.try_iter().count(), 1);
        // Too late for Studio, which then finds the new one saved and comes with that.
        let ask = |n, end| token(renew(dir.path(), NAME, &url, asked(n), end).unwrap());
        let soon = Instant::now() + Duration::from_millis(700);
        assert_eq!(ask(2, soon), "t/3");
        assert_eq!(ask(3, end), "t/3");
        assert_eq!(ask(3, end), "t/4");
        assert_eq!(seen.try_iter().count(), 2);
    }

    #[test]
    fn it_asks_once_the_line_is_back() {
        let dir = tempfile::tempdir().unwrap();
        let door = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = door.local_addr().unwrap().port();
        drop(door);
        let back = thread::spawn(move || {
            thread::sleep(Duration::from_millis(2500));
            roblox(port, Duration::ZERO).1
        });
        let url = format!("http://127.0.0.1:{port}/token");
        let end = Instant::now() + Duration::from_secs(9);
        let answer = renew(dir.path(), NAME, &url, asked(1), end).unwrap();
        assert_eq!(token(answer), "t/2");
        assert_eq!(back.join().unwrap().try_iter().count(), 1);
    }

    #[test]
    fn only_roblox_refuses_a_sign_in() {
        let dir = tempfile::tempdir().unwrap();
        for (told_status, page, status) in [
            (403, "<html>Not from here</html>", 502),
            (403, r#"{"error":"invalid_grant"}"#, 403),
            (407, "<html>Who are you?</html>", 307),
        ] {
            let door = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let url = format!("http://{}/token", door.local_addr().unwrap());
            // With and without the proxy of Windows.
            let times = 1 + (told_status == 407) as usize;
            let seen = thread::spawn(move || {
                let mut door = Some(door);
                for left in (0..times).rev() {
                    let (line, _) = door.as_ref().unwrap().accept().unwrap();
                    if left == 0 {
                        // Else it can still take the next try, which nobody answers.
                        door = None;
                    }
                    question(&line, "/token").unwrap();
                    let answer = Answer {
                        status: told_status,
                        body: page.into(),
                        ..Default::default()
                    };
                    (&line).write_all(&told(&answer)).unwrap();
                }
            });
            let end = Instant::now() + Duration::from_secs(30);
            let answer = renew(dir.path(), NAME, &url, asked(1), end).unwrap();
            assert_eq!(answer.unwrap().status, status);
            seen.join().unwrap();
        }
    }

    #[test]
    fn a_server_that_does_not_greet_gets_nothing() {
        let door = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("https://{}/token", door.local_addr().unwrap());
        let ask = |times, end| {
            let began = Instant::now();
            let access = WINHTTP_ACCESS_TYPE_NO_PROXY;
            let answer = ask(&url, "X-Of: Studio\r\n", "x", times, access, end);
            (
                answer.err().unwrap(),
                began.elapsed() < Duration::from_secs(8),
            )
        };
        let later = |ms| Instant::now() + Duration::from_millis(ms);
        assert_eq!(ask((1000, 500), later(60_000)), (Fault::Line, true));
        assert_eq!(ask((1000, 60_000), later(500)), (Fault::Line, true));
    }

    #[test]
    fn nothing_is_sent_twice_and_studio_tries_where_only_it_gets_out() {
        let dir = tempfile::tempdir().unwrap();
        let door = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let at = door.local_addr().unwrap();
        let url = format!("http://{at}/token");
        let end = Instant::now() + Duration::from_secs(30);
        let seen = thread::spawn(move || {
            let (line, _) = door.accept().unwrap();
            question(&line, "/token").unwrap();
            // Ends without an answer, as when the internet does.
        });
        assert!(
            renew(dir.path(), NAME, &url, asked(1), end)
                .unwrap()
                .is_none()
        );
        seen.join().unwrap();
        let soon = Instant::now();
        let none = renew(dir.path(), NAME, &url, asked(1), soon).unwrap();
        assert!(none.is_none());
        let only = Question {
            studio: true,
            ..asked(1)
        };
        let answer = renew(dir.path(), NAME, &url, only, end).unwrap().unwrap();
        assert_eq!(answer.status, 307);
        assert!(
            String::from_utf8(told(&answer))
                .unwrap()
                .contains(&format!("\r\nLocation: {url}?direct\r\n"))
        );
    }
}
