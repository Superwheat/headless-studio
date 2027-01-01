//! Studio exchanges its saved sign-in for a new one every 14 minutes. Roblox takes each only once, so
//! a Studio that ended between the question and the answer left everybody who shares its home signed
//! out (28 December 2026). Its request comes here instead (view.mm `startRequest`). A curl that
//! outlives Studio and this program asks Roblox and keeps the answer in a file. Whoever comes
//! with a used one again, as the next Studio does then, gets the answer from there.
//!
//! Where to sign in is the same to everybody. Each program of Studio asks for it as it starts, and
//! does nothing else until it knows. On a busy line that took up to ten seconds, so this program
//! asks and tells them all (first_answers.rs on Windows and Linux).
use renium_headless::listen;
use renium_ipc::{FIRST_QUESTIONS, TEST_QUESTION};
use serde_json::Value;
use std::fs::{self, DirBuilder, File};
use std::io::{Read, Result, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

const ROBLOX: &str = "https://apis.roblox.com/oauth/v1/token";
/// What Studio puts behind our address to ask where to sign in.
const WHERE: &str = "/where";
/// The age at which that answer is asked for again, and the one at which it is no longer given out.
const FRESH: Duration = Duration::from_secs(3600);
const GOOD: Duration = Duration::from_secs(24 * 3600);
/// Studio waits 20 s for the answer, see layout.py.
const PATIENCE: Duration = Duration::from_secs(18);
/// Seconds a new connection may take. Some to Roblox get no answer, and then the next one does.
const CONNECT: [&str; 9] = ["1", "1", "1", "2", "2", "3", "5", "8", "20"];
/// Answers that stay. Not all Studios may have seen the newest yet.
const KEPT: usize = 4;

#[derive(Default)]
struct Request {
    /// What follows our address.
    path: String,
    /// All that Studio sends along, a line each.
    headers: String,
    body: String,
}

#[derive(Default)]
struct Answer {
    status: u16,
    /// The lines that set cookies.
    cookies: String,
    body: Vec<u8>,
}

/// Where Studio sends the renewals of the sign-in saved in `folder`. All accounts of `home` ask in
/// the same place where to sign in.
pub fn serve(home: &Path, folder: &Path) -> Result<String> {
    static URLS: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());
    let mut urls = URLS.lock().unwrap();
    if let Some((_, url)) = urls.iter().find(|(of, _)| of == folder) {
        return Ok(url.clone());
    }
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let path = format!("/{}", listen::token()?);
    let port = listener.local_addr()?.port();
    // Studio tells who asks only where the name is Roblox's. It leads here, see studio.m.
    let url = format!("http://apis.roblox.com:{port}{path}");
    let dir = folder.join("renewals");
    // Asked for before Studio is there.
    let place = home.join("Library/HTTPStorages/where-to-sign-in.json");
    let place = move |seconds| {
        let end = Instant::now() + Duration::from_secs(seconds);
        where_to_sign_in(&place, FIRST_QUESTIONS[TEST_QUESTION], end)
    };
    place(0);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (path, dir, place) = (path.clone(), dir.clone(), place.clone());
            std::thread::spawn(move || {
                let Some(asked) = request(&stream, &path) else {
                    return;
                };
                let none = Answer {
                    status: 503,
                    ..Answer::default()
                };
                let end = Instant::now() + PATIENCE;
                let answer = match &*asked.path {
                    WHERE => place(1).map(|body| Answer {
                        status: 200,
                        body,
                        ..Answer::default()
                    }),
                    _ => renew(&dir, ROBLOX, asked, end).ok().flatten(),
                };
                let Answer {
                    status,
                    cookies,
                    body,
                } = answer.unwrap_or(none);
                let head = format!(
                    "HTTP/1.1 {status} \r\n{cookies}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = (&stream).write_all(&[head.as_bytes(), &body].concat());
            });
        }
    });
    urls.push((folder.into(), url.clone()));
    Ok(url)
}

/// The answer in `file`, which all who share this home use. It is asked for again once it is not `FRESH`,
/// and nobody waits for that. None if there is none by `end`: Studio then asks Roblox itself (view.mm).
fn where_to_sign_in(file: &Path, url: &'static str, end: Instant) -> Option<Vec<u8>> {
    static ASKS: AtomicBool = AtomicBool::new(false);
    let age = || {
        let at = fs::metadata(file).ok()?.modified().ok()?;
        Some(at.elapsed().unwrap_or_default())
    };
    if age().is_none_or(|age| age > FRESH) && !ASKS.swap(true, Ordering::Relaxed) {
        let file = file.to_owned();
        std::thread::spawn(move || {
            let _ = ask_where(&file, url);
            ASKS.store(false, Ordering::Relaxed);
        });
    }
    while age().is_none_or(|age| age > GOOD) {
        if Instant::now() > end {
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    fs::read(file).ok()
}

fn ask_where(file: &Path, url: &str) -> Result<()> {
    let mut curl = Command::new("/usr/bin/curl");
    crate::mac_way::tell(&mut curl);
    let answer = curl
        .args(["-qsf", "--compressed", "--connect-timeout", "2"])
        .args(["--max-time", "10", "--retry", "20", "--retry-delay", "1"])
        .args(["--retry-all-errors", "--retry-max-time", "30", url])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?
        .stdout;
    // A gateway may answer with a page of its own.
    if serde_json::from_slice::<Value>(&answer)?["token_endpoint"].is_string() {
        let part = file.with_extension(std::process::id().to_string());
        fs::write(&part, answer)?;
        fs::rename(part, file)?;
    }
    Ok(())
}

fn request(mut stream: &TcpStream, path: &str) -> Option<Request> {
    let wait = Some(Duration::from_secs(5));
    stream.set_read_timeout(wait).ok()?;
    let (mut got, mut part) = (Vec::new(), [0; 8192]);
    loop {
        let n = stream.read(&mut part).ok().filter(|n| *n > 0)?;
        got.extend_from_slice(&part[..n]);
        let mut headers = [httparse::EMPTY_HEADER; 48];
        let mut head = httparse::Request::new(&mut headers);
        let httparse::Status::Complete(start) = head.parse(&got).ok()? else {
            continue;
        };
        let rest = head.path?.strip_prefix(path)?;
        if !matches!(rest, "" | WHERE) {
            return None;
        }
        let mut length = 0;
        let mut asked = Request {
            path: rest.into(),
            ..Request::default()
        };
        for h in head.headers.iter() {
            let value = std::str::from_utf8(h.value).ok()?;
            match &*h.name.to_ascii_lowercase() {
                "content-length" => length = value.parse().ok()?,
                "host" | "connection" | "accept-encoding" | "expect" => {}
                _ => asked.headers += &format!("{}: {value}\n", h.name),
            }
        }
        if got.len() >= start + length {
            asked.body = String::from_utf8(got[start..start + length].into()).ok()?;
            return Some(asked);
        }
    }
}

/// The sign-in that a request uses up.
fn used(body: &str) -> Option<&str> {
    let mut parts = body.split('&');
    parts.find_map(|part| part.strip_prefix("refresh_token="))
}

/// What the answer in `dir` sets cookies with.
fn cookies(dir: &Path) -> String {
    let head = fs::read_to_string(dir.join("head")).unwrap_or_default();
    let of = |line: &&str| {
        let name = line.split(':').next().unwrap_or_default();
        name.eq_ignore_ascii_case("set-cookie")
    };
    let lines = head.lines().filter(of);
    lines.map(|line| format!("{line}\r\n")).collect()
}

/// The answer in `dir` for the one who comes with the sign-in `old`, and its age.
fn kept(dir: &Path, old: &str) -> Option<(Value, u64, String)> {
    let status = dir.join("status");
    let at = fs::metadata(&status).ok()?.modified().ok()?;
    let age = SystemTime::now().duration_since(at).unwrap_or_default();
    let body = fs::read_to_string(dir.join("request")).ok()?;
    if used(&body) != Some(old) || !fs::read_to_string(status).ok()?.starts_with("200 ") {
        return None;
    }
    let answer = fs::read(dir.join("answer")).ok()?;
    let answer = serde_json::from_slice(&answer).ok()?;
    Some((answer, age.as_secs(), cookies(dir)))
}

/// None while Roblox has not answered.
fn renew(dir: &Path, url: &str, asked: Request, end: Instant) -> Result<Option<Answer>> {
    let Request {
        headers, mut body, ..
    } = asked;
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    // curl has the lock too, as its error output, so the lock lasts as long as the question.
    let lock = File::create(dir.join("lock"))?;
    renium_headless::lock_until(&lock, end)?;
    let entries = fs::read_dir(dir)?.flatten().map(|entry| entry.path());
    let mut all: Vec<PathBuf> = entries.filter(|path| path.is_dir()).collect();
    all.sort();
    // Each answer has the next sign-in, which may be used up as well.
    for _ in 0..all.len() {
        let Some(old) = used(&body) else { break };
        let Some((mut answer, age, cookies)) = all.iter().rev().find_map(|dir| kept(dir, old))
        else {
            break;
        };
        let left = answer["expires_in"].as_u64().unwrap_or(0);
        let left = left.saturating_sub(age);
        if left > 120 {
            answer["expires_in"] = left.into();
            let body = answer.to_string().into_bytes();
            return Ok(Some(Answer {
                status: 200,
                cookies,
                body,
            }));
        }
        let Some(next) = answer["refresh_token"].as_str() else {
            break;
        };
        body = body.replacen(old, &encoded(next), 1);
    }
    for old in all.iter().rev().skip(KEPT - 1) {
        let _ = fs::remove_dir_all(old);
    }
    let at = SystemTime::UNIX_EPOCH.elapsed().unwrap_or_default();
    let new = dir.join(format!("{:020}", at.as_nanos()));
    DirBuilder::new().mode(0o700).create(&new)?;
    fs::write(new.join("headers"), &headers)?;
    fs::write(new.join("request"), &body)?;
    let mut answer = None;
    for connect in CONNECT.into_iter().chain(std::iter::repeat("20")) {
        let began = Instant::now();
        let mut curl = Command::new("/usr/bin/curl");
        crate::mac_way::tell(&mut curl);
        let mut curl = curl
            // The next sign-in is in the answer, and lost where nobody waits for it.
            .args(["-qs", "--compressed", "--max-time", "120"])
            .args(["--connect-timeout", connect])
            .args(["--data-binary", "@-", "-H", "@headers"])
            .args(["-D", "head", "-o", "answer"])
            // This comes last, so the answer is whole.
            .args(["-w", "%{http_code} %{size_request} %{http_connect}", url])
            .current_dir(&new)
            .stdin(File::open(new.join("request"))?)
            .stdout(File::create(new.join("status"))?)
            .stderr(Stdio::from(lock.try_clone()?))
            .process_group(0)
            .spawn()?;
        while curl.try_wait()?.is_none() {
            if Instant::now() > end {
                std::thread::spawn(move || curl.wait());
                return Ok(answer);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let result = fs::read_to_string(new.join("status"))?;
        let mut numbers = result.split(' ').map(|n| n.parse().unwrap_or(0));
        let [status, sent, proxy] = [(); 3].map(|()| numbers.next().unwrap_or(0u16));
        if status == 0 {
            // Where a proxy refuses the way, only the question for that went out. Without a line curl
            // is back at once.
            let refused = proxy != 0 && proxy / 100 != 2;
            if sent == 0 || refused {
                let pause = Duration::from_secs(1).saturating_sub(began.elapsed());
                if Instant::now() + pause < end {
                    std::thread::sleep(pause);
                    continue;
                }
            }
            // Else it may be used up. The next Studio finds out.
            break;
        }
        let body = fs::read(new.join("answer")).unwrap_or_default();
        let over = status == 200;
        // Another computer renews a sign-in of this account just now.
        let busy = String::from_utf8_lossy(&body).contains("concurrent_request");
        answer = Some(Answer {
            status,
            cookies: cookies(&new),
            body,
        });
        if over {
            return Ok(answer);
        }
        let pause = Duration::from_secs(2);
        if !(status == 429 || busy) || Instant::now() + pause > end {
            break;
        }
        std::thread::sleep(pause);
    }
    let _ = fs::remove_dir_all(new);
    Ok(answer)
}

fn encoded(text: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-._~".contains(&b);
    let letter = |b| match plain(b) {
        true => char::from(b).to_string(),
        false => format!("%{b:02X}"),
    };
    text.bytes().map(letter).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// Answers like Roblox: each sign-in works once, and the first connections get no answer.
    fn roblox(slow: Duration) -> (String, mpsc::Receiver<String>) {
        roblox_at("127.0.0.1:0", slow)
    }

    fn roblox_at(address: &str, slow: Duration) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind(address).unwrap();
        let url = format!("http://{}/token", listener.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut next = 1;
            for stream in listener.incoming().flatten() {
                let asked = request(&stream, "/token").unwrap();
                assert!(
                    asked.headers.contains("X-Of: Studio\n"),
                    "{}",
                    asked.headers
                );
                let old = used(&asked.body).unwrap().to_owned();
                tx.send(old.clone()).unwrap();
                std::thread::sleep(slow);
                let (status, body) = if old == format!("t%2F{next}") {
                    next += 1;
                    let new = json(next, 900);
                    (format!("200 \r\nset-cookie: c={next}; domain=.r.com"), new)
                } else {
                    ("400 ".into(), r#"{"error":"invalid_grant"}"#.into())
                };
                let n = body.len();
                write!(
                    &stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {n}\r\n\r\n{body}"
                )
                .unwrap();
            }
        });
        (url, rx)
    }

    fn json(n: u32, seconds: u32) -> String {
        format!(r#"{{"refresh_token":"t/{n}","expires_in":{seconds}}}"#)
    }

    fn asked(n: u32) -> Request {
        Request {
            headers: "X-Of: Studio\nContent-Type: application/x-www-form-urlencoded\n".into(),
            body: format!("client_id=7&refresh_token=t%2F{n}&grant_type=refresh_token"),
            ..Request::default()
        }
    }

    #[test]
    fn nobody_waits_for_a_newer_place_to_sign_in() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("where.json");
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://{}{WHERE}", listener.local_addr().unwrap()).leak();
        let [first, next] = [r#"{"token_endpoint":"a"}"#, r#"{"token_endpoint":"b"}"#];
        // The first connection breaks, and a later answer is none.
        let server = std::thread::spawn(move || {
            for body in ["", first, "{}", next] {
                let (stream, _) = listener.accept().unwrap();
                assert_eq!(request(&stream, "").unwrap().path, WHERE);
                let n = body.len();
                if n > 0 {
                    write!(
                        &stream,
                        "HTTP/1.1 200 \r\nContent-Length: {n}\r\n\r\n{body}"
                    )
                    .unwrap();
                }
            }
        });
        let soon = Instant::now() + Duration::from_secs(9);
        let ask = |end| where_to_sign_in(&file, url, end);
        let made = |ago| {
            let file = File::options().append(true).open(&file).unwrap();
            file.set_modified(SystemTime::now() - ago).unwrap();
        };
        assert_eq!(ask(Instant::now()), None);
        assert_eq!(ask(soon).unwrap(), first.as_bytes());
        made(FRESH * 2);
        while ask(Instant::now()).unwrap() != next.as_bytes() {
            assert!(Instant::now() < soon);
        }
        server.join().unwrap();
        made(GOOD * 2);
        assert_eq!(ask(Instant::now()), None);
    }

    fn token(answer: Option<Answer>) -> String {
        let answer = answer.unwrap();
        assert_eq!(answer.status, 200);
        let body: Value = serde_json::from_slice(&answer.body).unwrap();
        let token = body["refresh_token"].as_str().unwrap();
        let cookie = token.replace("t/", "set-cookie: c=") + "; domain=.r.com\r\n";
        assert_eq!(answer.cookies, cookie);
        token.into()
    }

    #[test]
    fn a_used_sign_in_gets_its_answer_again() {
        let dir = tempfile::tempdir().unwrap();
        let (url, seen) = roblox(Duration::ZERO);
        let soon = || Instant::now() + Duration::from_secs(5);
        let ask = |n| renew(dir.path(), &url, asked(n), soon()).unwrap();
        assert_eq!(token(ask(1)), "t/2");
        assert_eq!(token(ask(1)), "t/2");
        assert_eq!(seen.try_iter().count(), 1);
        // Its answer has run out by the time somebody comes with the used one again.
        for entry in fs::read_dir(dir.path()).unwrap().flatten() {
            if entry.path().is_dir() {
                fs::write(entry.path().join("answer"), json(2, 60)).unwrap();
            }
        }
        assert_eq!(token(ask(1)), "t/3");
        assert_eq!(token(ask(1)), "t/3");
        assert_eq!(token(ask(2)), "t/3");
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), ["t%2F2"]);
        assert_eq!(ask(7).unwrap().status, 400);
    }

    #[test]
    fn an_answer_that_nobody_waited_for_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let (url, seen) = roblox(Duration::from_millis(500));
        let gone = renew(dir.path(), &url, asked(1), Instant::now()).unwrap();
        assert!(gone.is_none());
        let end = Instant::now() + Duration::from_secs(5);
        assert_eq!(
            token(renew(dir.path(), &url, asked(1), end).unwrap()),
            "t/2"
        );
        assert_eq!(seen.try_iter().count(), 1);
    }

    #[test]
    fn a_renewal_waits_for_the_line() {
        let dir = tempfile::tempdir().unwrap();
        let free = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = free.local_addr().unwrap().to_string();
        drop(free);
        let url = format!("http://{address}/token");
        let back = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(2500));
            roblox_at(&address, Duration::ZERO).1
        });
        let end = Instant::now() + Duration::from_secs(9);
        let answer = renew(dir.path(), &url, asked(1), end).unwrap();
        assert_eq!(token(answer), "t/2");
        assert_eq!(back.join().unwrap().try_iter().count(), 1);
    }
}
