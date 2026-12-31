//! The way out of this Mac. Studio goes by the environment alone, as curl does. Where Roblox can only
//! be reached through the proxy that macOS is set to, also by a setup script (PAC), it is told of that.
use base64::{Engine as _, prelude::BASE64_STANDARD};
use percent_encoding::percent_decode_str;
use renium_ipc::UNTRUSTED;
use std::ffi::{c_char, c_void};
use std::net::{TcpStream, ToSocketAddrs};
use std::process::{Command, Stdio};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

pub const HOST: &str = "apis.roblox.com";
const URL: &str = "https://apis.roblox.com/";
const SECOND: Duration = Duration::from_secs(1);
/// A game may ask a server of its developer's at home.
const NEAR: &str = "localhost,::1,127.0.0.0/8,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16";

/// The proxy of macOS's, once nothing else leads to Roblox.
static NEEDED: Mutex<Option<String>> = Mutex::new(None);

fn set(names: &[&str]) -> Option<String> {
    let value = |name: &&str| std::env::var(name).ok().filter(|v| !v.is_empty());
    names.iter().find_map(value)
}

/// The proxy that the environment names for Roblox.
fn given() -> Option<String> {
    set(&["https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"])
}

/// Goes on in a thread of its own for as long as it is kept.
pub struct Search(mpsc::Receiver<Option<Found>>);
/// The error is what a proxy answered instead, if one did.
type Found = Result<(), Option<u32>>;

impl Search {
    pub fn new(end: Instant) -> Self {
        let (tell, found) = mpsc::channel();
        thread::spawn(move || {
            let last = find(end, || tell.send(None).is_ok());
            tell.send(Some(last))
        });
        Self(found)
    }

    /// What came of it, or none after `limit`.
    pub fn found(&self, limit: Duration) -> Option<Found> {
        let end = Instant::now() + limit;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match self.0.recv_timeout(left) {
                Ok(None) => (),
                Ok(found) => return found,
                Err(RecvTimeoutError::Timeout) => return None,
                Err(RecvTimeoutError::Disconnected) => return Some(Err(None)),
            }
        }
    }
}

/// Looks for a way until `end`, for as long as `waits` says.
pub fn find(end: Instant, mut waits: impl FnMut() -> bool) -> Found {
    let given = given().is_some();
    loop {
        let limit = end.saturating_duration_since(Instant::now());
        let limit = limit.min(6 * SECOND);
        let mut ways = vec![None];
        if !given {
            ways.extend(of_macos().map(Some));
        }
        let (tell, answers) = mpsc::channel();
        for way in ways {
            let tell = tell.clone();
            thread::spawn(move || {
                let leads = match &way {
                    None if !given => Ok(straight(limit)),
                    proxy => through(proxy.clone(), limit),
                };
                tell.send((way, leads))
            });
        }
        drop(tell);
        let mut refusal = None;
        while let Ok((way, leads)) = answers.recv() {
            match leads {
                Ok(true) => {
                    // The straight way may only be the slower one.
                    let straight =
                        way.is_none() || matches!(answers.recv_timeout(SECOND), Ok((_, Ok(true))));
                    *NEEDED.lock().unwrap() = way.filter(|_| !straight);
                    return Ok(());
                }
                Ok(false) => (),
                Err(answer) => refusal = Some(answer),
            }
        }
        // Nobody brings the name and password that a proxy asks for by waiting, nor a certificate.
        if matches!(refusal, Some(407 | UNTRUSTED)) || Instant::now() + SECOND >= end || !waits() {
            return Err(refusal);
        }
        thread::sleep(SECOND);
    }
}

/// What the first of several tries finds out. Some connections to Roblox get no answer, so another try
/// starts beside them after each second.
fn beside<T: Send + 'static>(
    limit: Duration,
    ask: impl Fn(Duration) -> T + Clone + Send + 'static,
) -> Option<T> {
    let end = Instant::now() + limit;
    let (tell, answer) = mpsc::channel();
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        let (tell, ask) = (tell.clone(), ask.clone());
        thread::spawn(move || tell.send(ask(left)));
        if let Ok(told) = answer.recv_timeout(left.min(SECOND)) {
            return Some(told);
        }
    }
    None
}

/// A failed renewal can make Studio sign itself out. Check the connection before launching it. Send no
/// request or account data.
fn straight(limit: Duration) -> bool {
    let Ok(addresses) = (HOST, 443).to_socket_addrs() else {
        return false;
    };
    let reached = beside(limit, move |left| {
        let end = Instant::now() + left;
        addresses.clone().any(|address| {
            let left = end.saturating_duration_since(Instant::now());
            TcpStream::connect_timeout(&address, left).is_ok()
        })
    });
    reached == Some(true)
}

/// Whether `proxy`, or else the one of the environment, leads to Roblox, or what it answered instead.
fn through(proxy: Option<String>, limit: Duration) -> Result<bool, u32> {
    beside(limit, move |left| ask_through(proxy.as_deref(), left)).unwrap_or(Ok(false))
}

/// Roblox is asked for a page that it does not have, by nobody.
fn ask_through(proxy: Option<&str>, limit: Duration) -> Result<bool, u32> {
    let mut curl = Command::new("/usr/bin/curl");
    curl.args(["-qsI", "-o", "/dev/null"])
        .args(["-w", "%{http_code} %{http_connect}"])
        .args(["--max-time", &limit.as_secs_f32().to_string()]);
    if let Some(proxy) = proxy {
        curl.args(["--proxy", proxy]);
    }
    let told = curl.arg(URL).stdin(Stdio::null()).output();
    if (told.as_ref()).is_ok_and(|out| out.status.code() == Some(UNTRUSTED as i32)) {
        return Err(UNTRUSTED);
    }
    let told = told.map(|out| String::from_utf8_lossy(&out.stdout).into_owned());
    let told = told.unwrap_or_default();
    let (page, way) = told.split_once(' ').unwrap_or(("000", ""));
    match way.parse::<u32>() {
        Ok(answer) if answer != 0 && answer / 100 != 2 => Err(answer),
        _ => Ok(page != "000"),
    }
}

/// Tells a program that loads something of Roblox's of the proxy it needs.
pub fn tell(program: &mut Command) {
    if let Some(proxy) = &*NEEDED.lock().unwrap() {
        program.env("https_proxy", proxy).env("http_proxy", proxy);
    }
}

pub fn tell_studio(studio: &mut Command) {
    tell(studio);
    if let Some(login) = given().and_then(|proxy| login(&proxy)) {
        studio.env("RENIUM_PROXY_LOGIN", login);
    }
    // Our plugin asks this program, and curl would take a proxy for that too.
    let near = match &*NEEDED.lock().unwrap() {
        Some(_) => NEAR,
        None => "localhost",
    };
    match set(&["no_proxy", "NO_PROXY"]) {
        Some(all) if all == "*" => studio,
        Some(some) => studio.env("no_proxy", format!("{some},{near}")),
        None => studio.env("no_proxy", near),
    };
}

/// The name and password for the proxy, as it wants to have them.
fn login(proxy: &str) -> Option<String> {
    let (scheme, at) = proxy.split_once("://").unwrap_or(("http", proxy));
    if !["http", "https"].contains(&&*scheme.to_ascii_lowercase()) {
        return None;
    }
    let login: Vec<u8> = percent_decode_str(at.rsplit_once('@')?.0).collect();
    Some(BASE64_STANDARD.encode(login))
}

/// Something of Core Foundation's.
type Ref = *const c_void;

/// `CFStreamClientContext`
#[repr(C)]
struct Context {
    version: isize,
    info: *mut c_void,
    functions: [usize; 3],
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopDefaultMode: Ref;
    fn CFRelease(one: Ref);
    fn CFEqual(one: Ref, other: Ref) -> u8;
    fn CFArrayGetCount(list: Ref) -> isize;
    fn CFArrayGetValueAtIndex(list: Ref, at: isize) -> Ref;
    fn CFDictionaryGetValue(from: Ref, key: Ref) -> Ref;
    fn CFStringGetCString(text: Ref, to: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFNumberGetValue(number: Ref, kind: isize, to: *mut i32) -> u8;
    fn CFURLCreateWithBytes(by: Ref, text: *const u8, n: isize, encoding: u32, base: Ref) -> Ref;
    fn CFRunLoopGetCurrent() -> Ref;
    fn CFRunLoopAddSource(to: Ref, source: Ref, mode: Ref);
    fn CFRunLoopRunInMode(mode: Ref, seconds: f64, once: u8) -> i32;
    fn CFRunLoopStop(one: Ref);
    fn CFRunLoopSourceInvalidate(source: Ref);
}

#[link(name = "CFNetwork", kind = "framework")]
unsafe extern "C" {
    static kCFProxyTypeKey: Ref;
    static kCFProxyTypeHTTP: Ref;
    static kCFProxyTypeHTTPS: Ref;
    static kCFProxyTypeSOCKS: Ref;
    static kCFProxyTypeAutoConfigurationURL: Ref;
    static kCFProxyAutoConfigurationURLKey: Ref;
    static kCFProxyHostNameKey: Ref;
    static kCFProxyPortNumberKey: Ref;
    fn CFNetworkCopySystemProxySettings() -> Ref;
    fn CFNetworkCopyProxiesForURL(url: Ref, settings: Ref) -> Ref;
    fn CFNetworkExecuteProxyAutoConfigurationURL(
        script: Ref,
        url: Ref,
        told: unsafe extern "C" fn(*mut c_void, Ref, Ref),
        context: *mut Context,
    ) -> Ref;
}
const UTF8: u32 = 0x0800_0100;
const I32: isize = 3;

/// One that is ours to release, or null.
struct Own(Ref);

impl Drop for Own {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: made for us, and released once.
            unsafe { CFRelease(self.0) }
        }
    }
}

fn address(text: &str) -> Own {
    let (none, size) = (std::ptr::null(), text.len() as isize);
    // SAFETY: as many bytes as it is told.
    Own(unsafe { CFURLCreateWithBytes(none, text.as_ptr(), size, UTF8, none) })
}

/// The proxy that macOS's settings name for Roblox.
fn of_macos() -> Option<String> {
    // SAFETY: each comes from the call before, and is looked at for null where that can fail.
    unsafe {
        let (settings, url) = (Own(CFNetworkCopySystemProxySettings()), address(URL));
        if settings.0.is_null() || url.0.is_null() {
            return None;
        }
        let list = Own(CFNetworkCopyProxiesForURL(url.0, settings.0));
        first(list.0, url.0)
    }
}

/// The first in a list of macOS's that Studio can use.
///
/// # Safety
/// An array of proxies or null, and the address they are for.
unsafe fn first(list: Ref, url: Ref) -> Option<String> {
    if list.is_null() {
        return None;
    }
    // SAFETY: the caller's array of dictionaries, whose keys say what lies there.
    unsafe {
        (0..CFArrayGetCount(list)).find_map(|at| {
            let one = CFArrayGetValueAtIndex(list, at);
            let kind = CFDictionaryGetValue(one, kCFProxyTypeKey);
            let is = |what: Ref| !kind.is_null() && CFEqual(kind, what) != 0;
            if is(kCFProxyTypeAutoConfigurationURL) {
                return scripted(
                    CFDictionaryGetValue(one, kCFProxyAutoConfigurationURLKey),
                    url,
                );
            }
            let scheme = if is(kCFProxyTypeHTTPS) || is(kCFProxyTypeHTTP) {
                "http"
            } else if is(kCFProxyTypeSOCKS) {
                "socks5h"
            } else {
                return None;
            };
            let host = CFDictionaryGetValue(one, kCFProxyHostNameKey);
            let number = CFDictionaryGetValue(one, kCFProxyPortNumberKey);
            let (mut name, mut port) = ([0u8; 256], 0);
            if host.is_null()
                || CFStringGetCString(host, name.as_mut_ptr().cast(), 256, UTF8) == 0
                || number.is_null()
                || CFNumberGetValue(number, I32, &mut port) == 0
            {
                return None;
            }
            let name = std::ffi::CStr::from_bytes_until_nul(&name).ok()?;
            let name = name.to_str().ok()?;
            let name = match name.contains(':') {
                true => format!("[{name}]"),
                false => name.into(),
            };
            Some(format!("{scheme}://{name}:{port}"))
        })
    }
}

/// What a setup script names for `url`.
///
/// # Safety
/// The addresses of both, or null.
unsafe fn scripted(script: Ref, url: Ref) -> Option<String> {
    struct Answer {
        url: Ref,
        proxy: Option<String>,
    }
    unsafe extern "C" fn told(to: *mut c_void, list: Ref, _: Ref) {
        // SAFETY: the answer below, on the thread that waits for it.
        unsafe {
            let to = &mut *to.cast::<Answer>();
            to.proxy = first(list, to.url);
            CFRunLoopStop(CFRunLoopGetCurrent());
        }
    }
    if script.is_null() {
        return None;
    }
    let mut answer = Answer { url, proxy: None };
    // SAFETY: the answer outlives the source, which calls nobody any more once it is invalid.
    unsafe {
        let mut context = Context {
            version: 0,
            info: (&raw mut answer).cast(),
            functions: [0; 3],
        };
        let source = CFNetworkExecuteProxyAutoConfigurationURL(script, url, told, &mut context);
        let source = Own(source);
        if source.0.is_null() {
            return None;
        }
        CFRunLoopAddSource(CFRunLoopGetCurrent(), source.0, kCFRunLoopDefaultMode);
        CFRunLoopRunInMode(kCFRunLoopDefaultMode, 3.0, 0);
        CFRunLoopSourceInvalidate(source.0);
    }
    answer.proxy
}

#[test]
fn a_proxy_gets_its_name_and_password() {
    let of = |proxy| login(proxy).unwrap_or_default();
    assert_eq!(of("http://me:p%40ss@a:3128/"), "bWU6cEBzcw==");
    assert_eq!(of("me:p/a@ss@a:3128"), "bWU6cC9hQHNz");
    assert_eq!(of("socks5h://me:pass@a:1080"), "");
    assert_eq!(of("http://a:3128"), "");
}

/// The parts of `mac/headless` that have nothing of Studio's: the rules by which its requests wait and
/// its connections count as lost, `hold.h` and `sockets.h`, and the writer of a film's frames, `png.h`.
#[test]
fn native_parts() {
    let folder = tempfile::tempdir().unwrap();
    let tests = concat!(env!("CARGO_MANIFEST_DIR"), "/../../mac/tests");
    for (source, clang, language) in [
        ("hold.cpp", "clang++", "-std=c++17"),
        ("png.cpp", "clang++", "-std=c++17"),
        ("sockets.c", "clang", "-std=gnu17"),
    ] {
        let program = folder.path().join(source).with_extension("");
        let mut clang = Command::new(clang);
        clang.args([language, "-Wall", "-Wextra", "-Werror", "-o"]);
        clang
            .arg(&program)
            .arg(format!("{tests}/{source}"))
            .arg("-lz");
        assert!(clang.status().unwrap().success());
        let out = Command::new(program).output().unwrap();
        let told = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{told}");
    }
}

#[test]
fn a_script_names_the_proxy() {
    use std::io::{Read, Write};
    for (says, proxy) in [
        ("PROXY a.test:81; DIRECT", Some("http://a.test:81")),
        ("SOCKS b.test:1080", Some("socks5h://b.test:1080")),
        ("DIRECT", None),
    ] {
        // macOS doesn't read them from files, and tries TLS first.
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let script = format!("http://{}/proxy.pac", server.local_addr().unwrap());
        thread::spawn(move || {
            let text = format!("function FindProxyForURL(url, host) {{ return '{says}' }}");
            for mut asked in server.incoming().flatten() {
                let _ = asked.read(&mut [0; 4096]);
                let _ = write!(
                    asked,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                    text.len()
                );
            }
        });
        let (script, url) = (address(&script), address(URL));
        // SAFETY: two addresses that live until it is done.
        let told = unsafe { scripted(script.0, url.0) };
        assert_eq!(told.as_deref(), proxy, "{says}");
    }
}
