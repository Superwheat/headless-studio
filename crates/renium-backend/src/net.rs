//! Upload and publish isolation under `RENIUM_ISOLATE_DIR`.
//!
//! When `RENIUM_ISOLATE_DIR` is unset, nothing is scanned or patched. When set, two
//! structurally discovered guards activate on `RobloxStudioBeta.exe`:
//! 1. Source stop on `PublishService`'s `AssetsUploadApiFlow` entry (found via the unique
//!    `"AssetMultiPartUpload\0"` dispatcher with its 3-callback epilogue): redirects straight
//!    to the function's own cleanup epilogue so TexturePack, AssetUpload, and CreateAssetAsync
//!    never start `AssetsUploadApiFlow` or issue upload telemetry/HTTP.
//! 2. Universal HTTP chokepoint on statically linked `curl_easy_setopt` (found via the single
//!    `"CURLOPT_URL\0"` / `0x2712` call site; Studio imports no WinHTTP, WinINet HTTP, or
//!    Qt5Network HTTP): rewrites `PUT`/`PATCH`/`DELETE`/`CURLOPT_UPLOAD` and every upload,
//!    publish, save-to-cloud, permission-mutation, S3, and Backtrace/Sentry crash-upload URL
//!    to `"blocked://isolated"`, which libcurl rejects synchronously in-process with zero DNS,
//!    socket, TCP, or TLS I/O while leaving sign-in and asset reads untouched.
use crate::{speed::Speed, trace::line};
use base64::{Engine, prelude::BASE64_STANDARD as STANDARD};
use core::ffi::{CStr, c_void};
use serde::Deserialize;
use std::cell::Cell;
use std::ffi::CString;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering::*};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows_sys::Win32::Networking::WinSock::{ADDRINFOA, freeaddrinfo, getaddrinfo};
use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::Environment::SetEnvironmentVariableW;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualProtect,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, Sleep};
use windows_sys::core::w;

mod again;
pub(crate) mod hold;
mod linked;
mod machine;
pub(crate) mod ping;
pub(crate) mod share;

#[derive(Default, Deserialize)]
pub(crate) struct Rules {
    #[serde(default)]
    pub curl_setopt: u32,
    #[serde(default)]
    pub upload_src: u32,
    #[serde(default)]
    pub upload_dst: u32,
    #[serde(default)]
    pub web_wait: u32,
    #[serde(default)]
    pub web_done: Vec<u32>,
    #[serde(default)]
    pub web_cancel: u32,
    #[serde(default)]
    pub web_add: u32,
    #[serde(default)]
    pub web_info: u32,
    #[serde(default)]
    pub web_set: u32,
    #[serde(default)]
    pub web_h2: u32,
    #[serde(default)]
    pub linked_waits: Vec<u32>,
    #[serde(default)]
    pub linked_may: u32,
    #[serde(default)]
    pub linked_put: u32,
    #[serde(default)]
    pub linked_slot: u32,
}

const CURLOPT_LOW_SPEED_LIMIT: u32 = 19;
const CURLOPT_LOW_SPEED_TIME: u32 = 20;
const CURLOPT_NOBODY: u32 = 44;
const CURLOPT_UPLOAD: u32 = 46;
const CURLOPT_POST: u32 = 47;
const CURLOPT_POSTFIELDSIZE: u32 = 60;
const CURLOPT_HTTPGET: u32 = 80;
const CURLOPT_TIMEOUT_MS: u32 = 155;
const CURLOPT_CONNECTTIMEOUT_MS: u32 = 156;
const CURLOPT_HAPPY_EYEBALLS_TIMEOUT_MS: u32 = 271;
/// The shortest limit of a question to Roblox.
const PATIENT_MS: usize = 20_000;
const CURLOPT_URL: u32 = 10002;
const CURLOPT_CAINFO: u32 = 10065;
const CURLOPT_NOPROXY: u32 = 10177;
const CURLOPT_PROXYHEADER: u32 = 10228;
const CURLOPT_POSTFIELDS: u32 = 10015;
const CURLOPT_HTTPHEADER: u32 = 10023;
const CURLOPT_CUSTOMREQUEST: u32 = 10036;
const CURLOPT_POSTFIELDSIZE_LARGE: u32 = 30120;

const FLAG_METHOD: u8 = 1;
const FLAG_MULTIPART: u8 = 2;
const FLAG_POST: u8 = 4;
const FLAG_PATCH: u8 = 8;
/// The body names the place of a publish test.
const FLAG_OWN_PLACE: u8 = 16;
/// The body names its experience.
const FLAG_OWN_UNIVERSE: u8 = 32;
/// The address given last is on this computer.
const FLAG_LOCAL: u8 = 64;
/// The body holds the id of one script and nothing else.
const FLAG_ONE_SCRIPT: u8 = 128;

#[repr(C)]
struct CurlSlist {
    data: *const i8,
    next: *const CurlSlist,
}

static CURL_SETOPT: AtomicUsize = AtomicUsize::new(0);
static ISOLATED: AtomicBool = AtomicBool::new(false);
static HANDLE_FLAGS: Mutex<Vec<(usize, u8)>> = Mutex::new(Vec::new());

const BLOCKED_URL_PATTERNS: &[&[u8]] = &[
    // AssetsUploadApiFlow (single-part create/update, multipart, status polling, proxy, OpenCloud)
    b"/assets/user-auth/",
    b"/assets/v1/",
    b"/engine-api/v1/proxy/assets",
    b"/engine-api/v1/proxy/operations/",
    // Legacy & service asset/place/package/script/avatar/material/capture/screenshot uploads
    b"/data/upload.ashx",
    b"/ide/publish/",
    b"/packages-api/",
    b"/creator-queue-api/",
    b"/user/cloud/v2/",
    b"/universes/removeplace",
    b"/places/create",
    b"createuniverse",
    b"/publish/",
    b"-publish/",
    b":batchpublish",
    b":multipartupload",
    b":changestate",
    b":copyinto",
    b":batchrequestaccess",
    b"/permissions",
    b"/avatar-creation-api/v1/upload",
    b"/asset-quality-api/v1/uploadasset",
    b"/material-generation/v2/upload-material",
    b"/content-captures-api/v1/upload-capture",
    b"/content-captures-api/v1/create-moment-video-upload-url",
    b"/posts-api/v1/content-posts/upload",
    b"/moderation-screenshot/",
    b"/rm3-evidence-filter/",
    b"/build/upload",
    b"/studio-user-settings/v1/user/studiodata/",
    b"upload.crashes.",
    b"backtrace.rbx.com",
    b"backtrace.io",
    b"sentry",
    b"amazonaws.com/",
    // Ends the saved sign-in of this PC.
    b"/oauth/v1/token/revoke",
    b"/logout",
];

const MACHINE: &[u8] = b"https://apis.roblox.com/validate-machine";
const EXPERIMENTS: &[u8] = b"https://apis.roblox.com/product-experimentation-platform/";

/// Narrow allow-list for HTTP POST under `RENIUM_ISOLATE_DIR` (sign-in and read-only batch
/// queries only, with those of [`QUESTIONS`]). Every other POST is blocked by default so unlisted
/// create/publish POSTs cannot slip through.
const ALLOWED_POST_PREFIXES: &[&[u8]] = &[
    b"https://auth.roblox.com/v1/",
    b"https://auth.roblox.com/v2/login",
    b"https://apis.roblox.com/oauth/",
    b"https://apis.roblox.com/auth-token-service/",
    b"https://apis.roblox.com/v1/grants",
    b"https://apis.roblox.com/access-management/",
    b"https://assetdelivery.roblox.com/",
    b"https://thumbnails.roblox.com/",
    b"https://apis.roblox.com/toolbox-service/v1/marketplace",
    b"https://apis.roblox.com/toolbox-service/v1/inventory/",
    b"https://apis.roblox.com/discovery-api/",
    b"https://apis.roblox.com/content-safety/",
    b"https://apis.roblox.com/user-blocking-api/",
    b"https://clientsettings.roblox.com/",
    b"https://clientsettingscdn.roblox.com/",
];

/// Beginnings of POSTs that only ask something, mostly for many at once. No path goes on after one
/// that ends in a name.
const QUESTIONS: &[&[u8]] = &[
    MACHINE,
    EXPERIMENTS,
    b"https://users.roblox.com/v1/users",
    b"https://users.roblox.com/v1/usernames/users",
    b"https://apis.roblox.com/user-profile-api/v1/user/profiles/get-profiles",
    b"https://apis.roblox.com/toolbox-service/v1/items/details",
    b"https://apis.roblox.com/toolbox-service/v2/assets:search",
    b"https://apis.roblox.com/game-passes/v1/game-passes:batchGet",
    b"https://apis.roblox.com/asset-permissions-api/v1/assets/check-",
    b"https://apis.roblox.com/experience-guidelines-service/v1beta1/multi-age-recommendation",
    b"https://apis.roblox.com/experience-guidelines-service/v1beta1/multi-creator-eligibility",
    b"https://develop.roblox.com/v1/universes/multiget",
    b"https://develop.roblox.com/v1/assets/latest-versions",
];

fn only_asks(url: &[u8]) -> bool {
    (QUESTIONS.iter()).any(|q| {
        url.strip_prefix(*q)
            .is_some_and(|rest| !rest.starts_with(b"/"))
    })
}

/// What publishing one place and working on it writes. `{u}` and `{p}` are the experience and its
/// place, `{n}` is any number. Studio's client follows no redirects by itself: each address it goes
/// to is judged on its own.
const GRANTED: &[&str] = &[
    "PATCH form apis.roblox.com/assets/user-auth/v1/assets/{p}",
    "PATCH develop.roblox.com/v2/universes/{u}/configuration",
    "POST develop.roblox.com/v1/universes/{u}/deactivate",
    "PATCH develop.roblox.com/v1/universes/{u}/teamcreate",
    "PATCH develop.roblox.com/v1/places/{p}",
    "POST apis.roblox.com/place-version-history-api/v1/{p}/version/{n}/notes",
];
/// The same, where the body names the place.
const GRANTED_BODY: &[&str] = &[
    "POST gamejoin.roblox.com/v1/team-create",
    "POST gamejoin.roblox.com/v1/team-create-preemptive",
    "POST form apis.roblox.com/publish/v1/scripts",
];
/// The same, where the body names the experience: may this account join its Team Create session?
const JOIN: &str = "POST apis.roblox.com/team-create-service/v1/collaboration/join";
/// A question of View Script History: the number Roblox has for the script in the body.
const SCRIPT_NUMBER: &str = "POST apis.roblox.com/universe-history/places/{p}/asset-mappings";

/// The experience and the place a publish test may write to.
#[derive(Clone, Copy)]
struct Own {
    universe: u64,
    place: u64,
}

/// Is `url` the whole address `rule` allows, but for its query?
fn fits(rule: &str, url: &str, own: Own) -> bool {
    let Some(at) = rule.find('{') else {
        let rest = url.strip_prefix(rule);
        return rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('?'));
    };
    let Some(rest) = url.strip_prefix(&rule[..at]) else {
        return false;
    };
    let digits = rest.find(|c: char| !c.is_ascii_digit());
    let (id, rest) = rest.split_at(digits.unwrap_or(rest.len()));
    let known = match &rule[at..at + 3] {
        "{u}" => id == own.universe.to_string(),
        "{p}" => id == own.place.to_string(),
        _ => !id.is_empty(),
    };
    known && fits(&rule[at + 3..], rest, own)
}

static OWN: Mutex<Option<Own>> = Mutex::new(None);

/// `RENIUM_TEST_EXPERIENCE` names the one experience an isolated run may write to:
/// `UNIVERSE:PLACE`.
fn read_test_experience() -> Option<Own> {
    let given = std::env::var("RENIUM_TEST_EXPERIENCE").unwrap_or_default();
    let (universe, place) = given.split_once(':')?;
    let number = |id: &str| id.parse().ok().filter(|id| *id != 0);
    Some(Own {
        universe: number(universe)?,
        place: number(place)?,
    })
}

/// May this isolated run write to `url`? `flags` are the request's.
fn granted(flags: u8, url: &[u8]) -> bool {
    let own = *OWN.lock().unwrap_or_else(|e| e.into_inner());
    own.is_some_and(|own| request(flags, url).is_some_and(|request| allowed(flags, &request, own)))
}

/// Method and address as [`GRANTED`] spells them.
fn request(flags: u8, url: &[u8]) -> Option<String> {
    let method = match flags & (FLAG_METHOD | FLAG_PATCH | FLAG_POST | FLAG_MULTIPART) {
        FLAG_POST => "POST",
        f if f == FLAG_POST | FLAG_MULTIPART => "POST form",
        f if f & FLAG_PATCH == 0 => return None,
        f if f & FLAG_MULTIPART != 0 => "PATCH form",
        _ => "PATCH",
    };
    let url = String::from_utf8_lossy(url).to_ascii_lowercase();
    Some(format!("{method} {}", url.strip_prefix("https://")?))
}

fn allowed(flags: u8, request: &str, own: Own) -> bool {
    let rules = |rules: &[&str]| rules.iter().any(|rule| fits(rule, request, own));
    rules(GRANTED)
        || flags & FLAG_OWN_PLACE != 0 && rules(GRANTED_BODY)
        || flags & FLAG_OWN_UNIVERSE != 0 && fits(JOIN, request, own)
        || flags & FLAG_ONE_SCRIPT != 0 && fits(SCRIPT_NUMBER, request, own)
}

/// What of the publish test a request's body, JSON or a form, names.
fn names(body: &[u8], own: Own) -> u8 {
    if let Ok(json) = serde_json::from_slice::<serde_json::Value>(body) {
        return (FLAG_OWN_PLACE * u8::from(json["placeId"] == own.place))
            | (FLAG_OWN_UNIVERSE * u8::from(json["UniverseId"] == own.universe))
            | (FLAG_ONE_SCRIPT * u8::from(one_script(&json)));
    }
    let form = String::from_utf8_lossy(body);
    let field = form.split_once("name=\"placeId\"");
    let place = field.and_then(|(_, rest)| rest.split_once("\r\n\r\n"));
    let value = place.and_then(|(_, value)| value.lines().next());
    FLAG_OWN_PLACE * u8::from(value == Some(&own.place.to_string()))
}

/// `{"instanceGuids": ["{5E609E70-...}"]}`
fn one_script(json: &serde_json::Value) -> bool {
    json["instanceGuids"][0].as_str().is_some_and(|id| {
        *json == serde_json::json!({ "instanceGuids": [id] })
            && (id.bytes()).all(|b| b.is_ascii_hexdigit() || b"{-}".contains(&b))
    })
}

/// No line to Roblox in the middle of a run: the file `offline` in the isolated folder holds a
/// part of the addresses that do not answer. The sign-in always does.
fn cut(url: &[u8]) -> bool {
    let Some(Some(root)) = crate::fs::isolate_dir() else {
        return false;
    };
    !contains_ci(url, b"/oauth/")
        && !contains_ci(url, b"auth.roblox.com")
        && std::fs::read_to_string(root.join("offline"))
            .is_ok_and(|part| !part.is_empty() && contains_ci(url, part.as_bytes()))
}

fn contains_ci(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

fn starts_with_ci(haystack: &[u8], prefix: &[u8]) -> bool {
    haystack.len() >= prefix.len() && haystack[..prefix.len()].eq_ignore_ascii_case(prefix)
}

/// The port at which the shell hands out what it asked Roblox ahead, and since when.
static FIRST_ANSWERS: OnceLock<(u16, Instant)> = OnceLock::new();

/// Where the shell has the answer to this question. Each once, and not when they are old: a second
/// try goes to Roblox.
fn first_answer(url: &[u8]) -> Option<CString> {
    static TAKEN: AtomicU8 = AtomicU8::new(0);
    let (port, since) = FIRST_ANSWERS.get()?;
    let mut questions = renium_ipc::FIRST_QUESTIONS.iter();
    let n = questions.position(|q| q.as_bytes() == url)?;
    if crate::qt::test_process() && n != renium_ipc::TEST_QUESTION {
        return None;
    }
    let first = TAKEN.fetch_or(1 << n, Relaxed) & (1 << n) == 0;
    (first && since.elapsed() < Duration::from_secs(8))
        .then(|| CString::new(format!("http://127.0.0.1:{port}/{n}")).ok())?
}

/// Where this engine sends its renewals of the sign-in, so that its end can't lose the answer
/// (renewals.rs of renium-headless). The engines of a test inherit it.
static RENEWALS: OnceLock<String> = OnceLock::new();

fn renewal(url: &[u8]) -> Option<CString> {
    let to = RENEWALS
        .get()
        .filter(|_| url == b"https://apis.roblox.com/oauth/v1/token")?;
    // Whoever cannot reach Roblox there leaves it to Studio then.
    let works = if hold::works() { "?works" } else { "" };
    CString::new(format!("{to}{works}")).ok()
}

fn is_ota_plugin_url(url: &[u8]) -> bool {
    contains_ci(url, b"setup.rbxcdn.com/plugins/")
}

/// The account's list of the plugins it has from the store. The engine loads none without it.
fn is_installed_plugins_url(url: &[u8]) -> bool {
    contains_ci(url, b"/studio-user-data-api/plugin-metadata")
}

fn is_blocked_url(url: &[u8]) -> bool {
    BLOCKED_URL_PATTERNS.iter().any(|pat| contains_ci(url, pat))
}

fn is_allowed_post_url(url: &[u8]) -> bool {
    !is_blocked_url(url)
        && (ALLOWED_POST_PREFIXES.iter().chain(QUESTIONS)).any(|prefix| starts_with_ci(url, prefix))
}

/// A plugin can post to the root of its local server with or without the trailing slash.
fn is_local(url: &[u8]) -> bool {
    [&b"http://127.0.0.1:"[..], b"http://localhost:"]
        .iter()
        .find_map(|name| url.strip_prefix(*name))
        .is_some_and(|rest| {
            let port = rest.split(|&b| b == b'/').next().unwrap();
            !port.is_empty() && port.iter().all(u8::is_ascii_digit)
        })
}

fn has_flag(handle: usize, flag: u8) -> bool {
    let list = HANDLE_FLAGS.lock().unwrap_or_else(|e| e.into_inner());
    list.iter().any(|(h, f)| *h == handle && f & flag != 0)
}

fn update_flags(handle: usize, set: u8, clear: u8) {
    let mut list = HANDLE_FLAGS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = list.iter().position(|(h, _)| *h == handle) {
        let f = &mut list[pos].1;
        *f = (*f & !clear) | set;
        if *f == 0 {
            list.swap_remove(pos);
        }
    } else if set != 0 {
        list.push((handle, set));
    }
}

fn take_flags(handle: usize) -> u8 {
    let mut list = HANDLE_FLAGS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = list.iter().position(|(h, _)| *h == handle) {
        list.swap_remove(pos).1
    } else {
        0
    }
}

unsafe fn has_multipart_header(mut node: *const CurlSlist) -> bool {
    for _ in 0..128 {
        if node.is_null() {
            break;
        }
        let data = unsafe { (*node).data };
        if !data.is_null() {
            let hdr = unsafe { CStr::from_ptr(data) }.to_bytes();
            if contains_ci(hdr, b"multipart/") {
                return true;
            }
        }
        node = unsafe { (*node).next };
    }
    false
}

fn should_block_request(flags: u8, url: &[u8]) -> Option<&'static str> {
    if flags == 0 {
        return None;
    }
    if flags & FLAG_METHOD != 0 {
        Some("method")
    } else if flags & FLAG_MULTIPART != 0 {
        Some("multipart")
    } else if is_blocked_url(url) {
        Some("url")
    } else if flags & FLAG_POST != 0 && !is_allowed_post_url(url) {
        Some("post")
    } else {
        None
    }
}

/// How often a server's only address is there. Some new connections get no answer until they give up
/// after 21 seconds, while others beside them get one at once: a few in a thousand on a quiet
/// computer, more than half for a while with 30 engines at work (28 Dec 2026, on rented computers;
/// whether Roblox or the way there leaves them out is not known). curl goes on to a server's next
/// address meanwhile and takes the first that answers, but all of roblox.com has only one.
const TRIES: usize = 12;

/// Whether `host` is one of Roblox's services. Its files come from many addresses elsewhere, Studio's
/// settings among them (`clientsettingscdn`). Some of those are IPv6, and where that leads nowhere
/// curl tries the others after 0.2 s.
fn is_service(host: &[u8]) -> bool {
    let ends = |name: &[u8]| {
        host.len() > name.len() && host[host.len() - name.len()..].eq_ignore_ascii_case(name)
    };
    ends(b".roblox.com") && !ends(b"cdn.roblox.com")
}

fn host_of(url: &[u8]) -> &[u8] {
    let rest = url.strip_prefix(b"https://").unwrap_or_default();
    rest.split(|b| b"/?:@".contains(b)).next().unwrap()
}

/// Put the only address of `found` there `TRIES` times.
unsafe fn repeat(found: *mut ADDRINFOA) {
    // SAFETY: a list from getaddrinfo, which nobody else has yet.
    unsafe {
        if (*found).ai_next.is_null() {
            let again = ADDRINFOA {
                ai_canonname: std::ptr::null_mut(),
                ..*found
            };
            let again = Box::leak(Box::new([again; TRIES - 1]));
            for i in 1..again.len() {
                again[i - 1].ai_next = &mut again[i];
            }
            (*found).ai_next = again.as_mut_ptr();
        }
    }
}

unsafe extern "system" fn look_up(
    host: *const u8,
    service: *const u8,
    hints: *const ADDRINFOA,
    found: *mut *mut ADDRINFOA,
) -> i32 {
    // SAFETY: the caller's own arguments.
    unsafe {
        let error = getaddrinfo(host, service, hints, found);
        if error == 0 && !host.is_null() && is_service(CStr::from_ptr(host.cast()).to_bytes()) {
            repeat(*found);
        }
        error
    }
}

unsafe extern "system" fn forget(found: *const ADDRINFOA) {
    // SAFETY: a list from `look_up`. Only the entries of `repeat` share an address.
    unsafe {
        let first = found.cast_mut();
        if !first.is_null()
            && let next = (*first).ai_next
            && !next.is_null()
            && (*next).ai_addr == (*first).ai_addr
        {
            (*first).ai_next = std::ptr::null_mut();
            drop(Box::from_raw(next.cast::<[ADDRINFOA; TRIES - 1]>()));
        }
        freeaddrinfo(found);
    }
}

/// The file in `SSL_CERT_FILE` with the certificates to trust, as other programs take it. Behind a proxy
/// that opens the connections that has its own. Studio trusts only those that come with it.
fn trusted() -> Option<&'static CStr> {
    static FILE: std::sync::LazyLock<Option<CString>> = std::sync::LazyLock::new(|| {
        let mut file = std::env::var("SSL_CERT_FILE").ok()?;
        if file.starts_with('/') {
            // Linux's own path.
            file = format!(r"\\?\unix{}", file.replace('/', r"\"));
        }
        let there = std::path::Path::new(&file).is_file();
        there.then(|| CString::new(file).ok()).flatten()
    });
    FILE.as_deref()
}

/// Studio's curl was built without the part that signs in to a proxy, and leaves out the name and
/// password in `HTTPS_PROXY`. So they are a line of their own, which only the proxy gets.
fn proxy_login() -> Option<usize> {
    static LINE: std::sync::LazyLock<Option<usize>> = std::sync::LazyLock::new(|| {
        let value = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
        let proxy = value("https_proxy").or_else(|| value("all_proxy"))?;
        let (scheme, at) = proxy.split_once("://").unwrap_or(("http", &proxy));
        let login = at.rsplit_once('@')?.0;
        if !["http", "https"].contains(&&*scheme.to_ascii_lowercase()) {
            return None;
        }
        let login: Vec<u8> = percent_encoding::percent_decode_str(login).collect();
        let text = format!("Proxy-Authorization: Basic {}", STANDARD.encode(login));
        let data = CString::new(text).ok()?.into_raw();
        let next = std::ptr::null();
        Some(Box::into_raw(Box::new(CurlSlist { data, next })) as usize)
    });
    *LINE
}

unsafe extern "C" fn curl_setopt_hook(handle: *mut c_void, option: u32, mut arg: usize) -> i32 {
    let genuine: unsafe extern "C" fn(*mut c_void, u32, usize) -> i32 =
        unsafe { std::mem::transmute(CURL_SETOPT.load(Acquire)) };
    // The handle that got a limit last, and how long. Its address comes next.
    thread_local!(static LIMIT: Cell<(usize, usize)> = const { Cell::new((0, 0)) });
    let isolated = ISOLATED.load(Relaxed);
    if option == machine::HEADER_FUNCTION && crate::headless::no_shell() {
        machine::remember(handle as usize, arg);
    }
    if option == CURLOPT_CAINFO
        && arg != 0
        && let Some(file) = trusted()
    {
        arg = file.as_ptr() as usize;
    }
    if option == CURLOPT_TIMEOUT_MS {
        LIMIT.set((handle as usize, arg));
    }
    let h = handle as usize;
    arg = again::set(h, option, arg);
    // SAFETY: Studio's own option for its own handle.
    unsafe { linked::asks(h, option, arg) };
    if !isolated && option != CURLOPT_URL {
        return unsafe { genuine(handle, option, arg) };
    }
    let mut poison_url = false;
    match option {
        CURLOPT_UPLOAD if arg != 0 => {
            update_flags(h, FLAG_METHOD, 0);
            poison_url = true;
        }
        CURLOPT_HTTPHEADER => {
            if unsafe { has_multipart_header(arg as *const CurlSlist) } {
                update_flags(h, FLAG_MULTIPART, 0);
            } else {
                update_flags(h, 0, FLAG_MULTIPART);
            }
        }
        CURLOPT_POST | CURLOPT_POSTFIELDS | CURLOPT_POSTFIELDSIZE | CURLOPT_POSTFIELDSIZE_LARGE
            if arg != 0 =>
        {
            update_flags(h, FLAG_POST, 0);
            if option == CURLOPT_POSTFIELDS {
                let body = unsafe { CStr::from_ptr(arg as *const i8) }.to_bytes();
                let own = *OWN.lock().unwrap_or_else(|e| e.into_inner());
                let named = own.map_or(0, |own| names(body, own));
                update_flags(
                    h,
                    named,
                    FLAG_OWN_PLACE | FLAG_OWN_UNIVERSE | FLAG_ONE_SCRIPT,
                );
            }
        }
        CURLOPT_HTTPGET | CURLOPT_NOBODY if arg != 0 => {
            update_flags(h, 0, FLAG_POST | FLAG_METHOD | FLAG_PATCH);
        }
        CURLOPT_CUSTOMREQUEST if arg != 0 => {
            let method = unsafe { CStr::from_ptr(arg as *const i8) }.to_bytes();
            if method.eq_ignore_ascii_case(b"PUT")
                || method.eq_ignore_ascii_case(b"PATCH")
                || method.eq_ignore_ascii_case(b"DELETE")
            {
                let patch = method.eq_ignore_ascii_case(b"PATCH");
                let (set, clear) = if patch {
                    (FLAG_PATCH, 0)
                } else {
                    (0, FLAG_PATCH)
                };
                update_flags(h, FLAG_METHOD | set, clear);
                poison_url = true;
            } else if method.eq_ignore_ascii_case(b"POST") {
                update_flags(h, FLAG_POST, 0);
            } else if method.eq_ignore_ascii_case(b"GET") || method.eq_ignore_ascii_case(b"HEAD") {
                update_flags(h, 0, FLAG_POST | FLAG_METHOD | FLAG_PATCH);
            }
        }
        CURLOPT_URL if arg != 0 => {
            let flags = if isolated { take_flags(h) } else { 0 };
            let url = unsafe { CStr::from_ptr(arg as *const i8) }.to_bytes();
            if let Some(header) = machine::observe(h, url) {
                // SAFETY: this is the header callback just given to this handle, wrapped
                // to read only the server's allowance for subsequent launches.
                let header = again::set(h, machine::HEADER_FUNCTION, header);
                unsafe { genuine(handle, machine::HEADER_FUNCTION, header) };
            }
            // Locate long pauses before StudioIxpSettings without logging any part of the URL.
            if crate::trace::enabled() {
                if url.starts_with(MACHINE) {
                    line(format_args!("web: preparing machine check"));
                } else if url.starts_with(EXPERIMENTS) {
                    line(format_args!("web: preparing experiment request"));
                }
            }
            // Without an answer for a second, the next try starts beside the first.
            if is_service(host_of(url)) {
                unsafe { genuine(handle, CURLOPT_HAPPY_EYEBALLS_TIMEOUT_MS, 1000) };
                // Studio gives some questions three seconds, such as whether the user may open the
                // place, and it doesn't open where one fails. That a connection went silent is
                // known after ten. So these have more, once they are connected.
                let (of, limit) = LIMIT.get();
                if of == h && (1..PATIENT_MS).contains(&limit) && Speed::BrokenLine.on() {
                    unsafe {
                        genuine(handle, CURLOPT_CONNECTTIMEOUT_MS, limit);
                        genuine(handle, CURLOPT_TIMEOUT_MS, PATIENT_MS);
                    }
                }
            }
            if let Some(login) = proxy_login() {
                unsafe { genuine(handle, CURLOPT_PROXYHEADER, login) };
            }
            share::asks(h, url);
            again::asks(h, hold::may_ask_again(url));
            // Studio gives a file a minute and an upload two, however large it is and however slow
            // the line. That is the time without a byte now. The last of an upload can be on its way
            // for longer, after curl has handed it over.
            let limits = if hold::is_file(url) {
                Some((600_000, 60))
            } else {
                hold::is_upload(url).then_some((3_600_000, 300))
            };
            if let Some((all, still)) = limits.filter(|_| Speed::BrokenLine.on()) {
                unsafe {
                    genuine(handle, CURLOPT_TIMEOUT_MS, all);
                    genuine(handle, CURLOPT_LOW_SPEED_LIMIT, 1);
                    genuine(handle, CURLOPT_LOW_SPEED_TIME, still);
                }
            }
            // A player has no character until this is answered or fails, and then gets the plain
            // one. Where the connection is lost, that took Studio 21 seconds.
            if contains_ci(url, b"/avatar/avatar-fetch/") {
                unsafe { genuine(handle, CURLOPT_CONNECTTIMEOUT_MS, 5000) };
            }
            let without = crate::headless::on() && crate::fs::own_plugins().is_none();
            // Studio gives the initial list only three seconds. A timeout skips every
            // store plugin for the entire session. Leave updates and permissions alone.
            if !without
                && crate::headless::no_shell()
                && url
                    .strip_prefix(b"https://apis.roblox.com/studio-user-data-api/plugin-metadata")
                    .is_some_and(|tail| tail.is_empty() || tail.starts_with(b"?"))
            {
                unsafe {
                    genuine(handle, CURLOPT_CONNECTTIMEOUT_MS, 15_000);
                    genuine(handle, CURLOPT_TIMEOUT_MS, 15_000);
                }
            }
            if is_ota_plugin_url(url) || without && is_installed_plugins_url(url) {
                if crate::trace::enabled() {
                    line(format_args!(
                        "net: blocked plugin URL {:?}",
                        String::from_utf8_lossy(url)
                    ));
                }
                arg = c"blocked://isolated".as_ptr() as usize;
            } else if isolated && cut(url) {
                line(format_args!(
                    "net: no line to {:?}",
                    String::from_utf8_lossy(url)
                ));
                arg = c"blocked://isolated".as_ptr() as usize;
            } else if isolated && is_local(url) {
                update_flags(h, FLAG_LOCAL, 0);
            } else if isolated && granted(flags, url) {
                line(format_args!(
                    "net: granted {} {:?}",
                    if flags & FLAG_PATCH != 0 {
                        "PATCH"
                    } else {
                        "POST"
                    },
                    String::from_utf8_lossy(url)
                ));
            } else if isolated && let Some(reason) = should_block_request(flags, url) {
                line(format_args!(
                    "net: blocked URL {:?} ({reason}) under RENIUM_ISOLATE_DIR",
                    String::from_utf8_lossy(url)
                ));
                arg = c"blocked://isolated".as_ptr() as usize;
            } else if isolated && crate::trace::enabled() {
                let page = url.split(|b| *b == b'?').next().unwrap_or(url);
                let page = String::from_utf8_lossy(page);
                line(format_args!("net: url accepted {page}"));
            }
            if let Some(near) = first_answer(url).or_else(|| renewal(url)) {
                line(format_args!(
                    "net: the shell answers {}",
                    String::from_utf8_lossy(url)
                ));
                let near = near.as_ptr() as usize;
                return unsafe {
                    genuine(handle, CURLOPT_NOPROXY, c"127.0.0.1".as_ptr() as usize);
                    genuine(handle, option, near)
                };
            }
        }
        _ => {}
    }
    if poison_url && !has_flag(h, FLAG_LOCAL) {
        line(format_args!(
            "net: blocked a request that writes under RENIUM_ISOLATE_DIR"
        ));
        unsafe { genuine(handle, CURLOPT_URL, c"blocked://isolated".as_ptr() as usize) };
    }
    unsafe { genuine(handle, option, arg) }
}

static WEB_WAIT: AtomicUsize = AtomicUsize::new(0);
/// Under Wine a longer answer gathers for so many milliseconds between two looks, after as many looks
/// as a short one takes.
const GATHER: u32 = 5;
const SHORT: u32 = 12;

/// Studio's web thread waits here for what comes, for a new request and for the next of curl's own
/// timers. While a request is open it asks for one millisecond at the most, and under Wine each look
/// asks its server several times. So it is a second.
unsafe extern "C-unwind" fn web_wait(lock: usize, client: usize, most: i32) -> usize {
    // When it looked last, and how often in a row something was there at once.
    thread_local!(static LOOKED: Cell<(Option<Instant>, u32)> = const { Cell::new((None, 0)) });
    let (at, row) = LOOKED.get();
    let since = at.map_or(GATHER, |at| at.elapsed().as_millis() as u32);
    let row = if since < GATHER { row + 1 } else { 0 };
    if row > SHORT && crate::window::wine().is_some() {
        // SAFETY: a plain wait, for which Wine does not ask its server.
        unsafe { Sleep(GATHER - since) };
    }
    LOOKED.set((Some(Instant::now()), row));
    // SAFETY: the function of the redirected call, with its own arguments.
    unsafe {
        let genuine: unsafe extern "C-unwind" fn(usize, usize, i32) -> usize =
            std::mem::transmute(WEB_WAIT.load(Acquire));
        crate::sockets::web_thread();
        let ms = if most == 1 { 999 } else { most };
        genuine(lock, client, hold::timeout(crate::sockets::web_timeout(ms)))
    }
}

extern "C" fn on_upload_dispatcher_blocked() {
    line(format_args!(
        "net: blocked PublishService upload dispatcher call under RENIUM_ISOLATE_DIR"
    ));
}

pub(crate) unsafe fn patch_code(addr: usize, bytes: &[u8]) -> bool {
    let mut old = 0;
    unsafe {
        if VirtualProtect(addr as _, bytes.len(), PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return false;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), addr as *mut u8, bytes.len());
        VirtualProtect(addr as _, bytes.len(), old, &mut old);
        FlushInstructionCache(GetCurrentProcess(), addr as _, bytes.len());
    }
    true
}

/// Install manifest-derived network blocks: always stops built-in OTA plugin downloads
/// (matching `fs.rs`'s unconditional `OTAPlugins` disk block), and enables upload/publish
/// isolation when `RENIUM_ISOLATE_DIR` is set.
pub(crate) fn install(base: usize, rules: &Rules) {
    // renium-headless --plugin keeps the user's own files out but not the internet.
    let isolated =
        crate::fs::isolate_dir().is_some() && crate::trace::env("RENIUM_ONLINE").is_none();
    ISOLATED.store(isolated, Release);
    let port = crate::trace::env("RENIUM_FIRST_ANSWERS").and_then(|p| p.parse().ok());
    // Only the headless driver keeps the listener open for the test processes.
    if !crate::headless::no_shell() {
        unsafe { SetEnvironmentVariableW(w!("RENIUM_FIRST_ANSWERS"), std::ptr::null()) };
    }
    if Speed::FirstAnswers.on()
        && let Some(port) = port
    {
        let _ = FIRST_ANSWERS.set((port, Instant::now()));
    }
    if let Some(to) = crate::trace::env("RENIUM_RENEWALS").filter(|to| is_local(to.as_bytes())) {
        let _ = RENEWALS.set(to);
    }
    let own = isolated.then(read_test_experience).flatten();
    *OWN.lock().unwrap_or_else(|e| e.into_inner()) = own;

    if rules.web_wait != 0 && Speed::WebWait.on() {
        let call = base + rules.web_wait as usize;
        // SAFETY: the manifest names the call in the mapped host image, which has not started yet.
        unsafe {
            crate::frame::redirect_call(base, call, web_wait as *const () as usize, &WEB_WAIT)
        };
    }
    // SAFETY: as above.
    unsafe { hold::install(base, rules) };

    // Layer 1: short-circuit PublishService's AssetsUploadApiFlow dispatcher to its own cleanup
    // epilogue so TexturePack/AssetUpload/CreateAssetAsync never start AssetsUploadApiFlow. A place
    // is uploaded this way too, so a publish test has only layer 2, which knows its place.
    if isolated && own.is_none() {
        let mut dispatcher_blocked = false;
        if rules.upload_src != 0 && rules.upload_dst != 0 {
            let (src, dst) = (rules.upload_src as usize, rules.upload_dst as usize);
            let thunk = unsafe {
                VirtualAlloc(
                    std::ptr::null(),
                    40,
                    MEM_COMMIT | MEM_RESERVE,
                    PAGE_EXECUTE_READWRITE,
                )
            } as usize;
            if thunk != 0 {
                let mut tbuf = [0u8; 34];
                tbuf[..4].copy_from_slice(&[0x48, 0x83, 0xEC, 0x20]);
                tbuf[4..6].copy_from_slice(&[0x48, 0xB8]);
                let cb = on_upload_dispatcher_blocked as *const () as usize;
                tbuf[6..14].copy_from_slice(&cb.to_le_bytes());
                tbuf[14..16].copy_from_slice(&[0xFF, 0xD0]);
                tbuf[16..20].copy_from_slice(&[0x48, 0x83, 0xC4, 0x20]);
                tbuf[20..26].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
                tbuf[26..34].copy_from_slice(&(base + dst).to_le_bytes());
                unsafe {
                    std::ptr::copy_nonoverlapping(tbuf.as_ptr(), thunk as *mut u8, tbuf.len());
                    FlushInstructionCache(GetCurrentProcess(), thunk as _, tbuf.len());
                }
                let mut jmp = [0u8; 14];
                jmp[..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
                jmp[6..14].copy_from_slice(&thunk.to_le_bytes());
                if unsafe { patch_code(base + src, &jmp) } {
                    dispatcher_blocked = true;
                    line(format_args!(
                        "net: blocked PublishService upload dispatcher {src:#x} -> {dst:#x}"
                    ));
                }
            }
        }
        if !dispatcher_blocked {
            line(format_args!(
                "net: WARNING PublishService upload dispatcher not patched under RENIUM_ISOLATE_DIR"
            ));
        }
    }

    // Layer 2: universal curl_easy_setopt detour covering every HTTP request in Studio.
    let mut curl_hooked = false;
    if rules.curl_setopt != 0 {
        let target_rva = rules.curl_setopt as usize;
        let target = base + target_rva;
        const PROLOGUE: [u8; 14] = [
            0x89, 0x54, 0x24, 0x10, 0x4C, 0x89, 0x44, 0x24, 0x18, 0x4C, 0x89, 0x4C, 0x24, 0x20,
        ];
        // SAFETY: the manifest names a function in the mapped host image.
        let there = unsafe { *(target as *const [u8; 14]) };
        // A jump that rbx has put there first moves like the function's own beginning.
        if there == PROLOGUE || there[..6] == [0xFF, 0x25, 0, 0, 0, 0] {
            let tramp = unsafe {
                VirtualAlloc(
                    std::ptr::null(),
                    28,
                    MEM_COMMIT | MEM_RESERVE,
                    PAGE_EXECUTE_READWRITE,
                )
            } as usize;
            if tramp != 0 {
                let mut tbuf = [0u8; 28];
                tbuf[..14].copy_from_slice(&there);
                tbuf[14..20].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
                tbuf[20..28].copy_from_slice(&(target + 14).to_le_bytes());
                unsafe {
                    std::ptr::copy_nonoverlapping(tbuf.as_ptr(), tramp as *mut u8, 28);
                    FlushInstructionCache(GetCurrentProcess(), tramp as _, 28);
                }
                CURL_SETOPT.store(tramp, Release);
                let mut detour = [0u8; 14];
                detour[..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
                let hook = curl_setopt_hook as *const () as usize;
                detour[6..14].copy_from_slice(&hook.to_le_bytes());
                if unsafe { patch_code(target, &detour) } {
                    curl_hooked = true;
                    // The entries go with the list they were added to.
                    for (name, hook) in [
                        ("freeaddrinfo", forget as *const () as usize),
                        ("getaddrinfo", look_up as *const () as usize),
                    ] {
                        // SAFETY: the mapped host image; the hooks have the signatures of the two.
                        let done =
                            unsafe { crate::iat::redirect(base as _, "WS2_32.dll", name, hook) };
                        if !matches!(done, Ok(crate::iat::Redirect::Done(_))) {
                            line(format_args!("net: no second try, {name} is not redirected"));
                            break;
                        }
                    }
                    line(format_args!(
                        "net: hooked curl_easy_setopt at {target_rva:#x}"
                    ));
                }
            }
        }
    }
    if !curl_hooked && isolated {
        crate::trace::fault(
            crate::fault::IMPORT,
            "net: failed to hook curl_easy_setopt under RENIUM_ISOLATE_DIR",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_all_upload_and_publish_urls() {
        for url in [
            // AssetsUploadApiFlow: single-part, update, multipart, status polling, proxy, OpenCloud
            "https://apis.roblox.com/assets/user-auth/v1/assets",
            "https://apis.roblox.com/assets/user-auth/v1/assets/123456",
            "https://apis.roblox.com/assets/user-auth/v1/assets/123456/versions",
            "https://apis.roblox.com/assets/user-auth/v1/assets/123456/versions/2:changeState",
            "https://apis.roblox.com/assets/user-auth/v1/assets:batchPublish",
            "https://apis.roblox.com/assets/user-auth/v1/assets:multipartUpload",
            "https://apis.roblox.com/assets/user-auth/v1/assets/123456:multipartUpload",
            "https://apis.roblox.com/assets/user-auth/v1/operations/op-guid",
            "https://apis.roblox.com/assets/user-auth/v1/operations/op-guid:multipartUpload",
            "https://apis.roblox.com/assets/user-auth/v1/operations/op-guid:multipartUploadChunkComplete",
            "https://apis.roblox.com/assets/user-auth/v1/operations/op-guid:multipartUploadComplete",
            "https://apis.roblox.com/assets/v1/assets",
            "https://apis.roblox.com/engine-api/v1/proxy/assets",
            "https://apis.roblox.com/engine-api/v1/proxy/assets/123456",
            "https://apis.roblox.com/engine-api/v1/proxy/operations/op-guid",
            // Other create/publish/upload/permission/crash endpoints in RobloxStudioBeta.exe
            "https://data.roblox.com/Data/Upload.ashx?assetid=0",
            "https://data.roblox.com/ide/publish/UploadExistingAsset",
            "https://data.roblox.com/ide/publish/UploadNewImage",
            "https://data.roblox.com/ide/publish/UploadNewMesh",
            "https://data.roblox.com/ide/publish/UploadNewMeshPart",
            "https://data.roblox.com/ide/publish/uploadnewanimation",
            "https://data.roblox.com/ide/publish/uploadnewasset",
            "https://apis.roblox.com/packages-api/v1/packages/assets/123/versions/1",
            "https://apis.roblox.com/creator-queue-api/queue/v1/universes/1/publish",
            "https://apis.roblox.com/creator-queue-api/queue/v1/universes/1/commit",
            "https://apis.roblox.com/publish/v1/Scripts",
            "https://apis.roblox.com/avatar-assets-publish/v1/mesh-hidden-surface-removal-assets",
            "https://apis.roblox.com/avatar-creation-api/v1/upload/",
            "https://apis.roblox.com/asset-quality-api/v1/UploadAsset",
            "https://apis.roblox.com/material-generation/v2/upload-material-async",
            "https://apis.roblox.com/content-captures-api/v1/upload-capture-with-asset",
            "https://apis.roblox.com/content-captures-api/v1/create-moment-video-upload-url",
            "https://apis.roblox.com/posts-api/v1/content-posts/upload",
            "https://apis.roblox.com/moderation-screenshot/v2/upload-screenshots",
            "https://apis.roblox.com/rm3-evidence-filter/v1/upload-studio-screenshot",
            "https://apis.roblox.com/asset-permissions-api/v1/assets/permissions",
            "https://apis.roblox.com/asset-permissions-api/v1/assets/12345/permissions",
            "https://apis.roblox.com/asset-permissions-api/v1/assets/permissions:batchRequestAccess",
            "https://apis.roblox.com/asset-permissions-api/v1/universes/1/permissions:copyInto",
            "https://apis.roblox.com/studio-user-settings/v1/user/studiodata/CloudEditKey_placeId0",
            "https://apis.roblox.com/user/cloud/v2/universes/1/places/2",
            "https://s3.us-east-1.amazonaws.com/bucket/chunk-1",
            "https://upload.crashes.rbxinfra.com/post",
            "https://uploads.backtrace.rbx.com/post",
            "https://sentry-relay.rbxinfra.com/api/1/envelope/",
            "https://apis.roblox.com/oauth/v1/token/revoke",
            "https://auth.roblox.com/v1/logout",
        ] {
            assert!(is_blocked_url(url.as_bytes()), "must block {url}");
            assert!(
                !is_allowed_post_url(url.as_bytes()),
                "POST allow-list must deny {url}"
            );
        }
    }

    #[test]
    fn allows_signin_and_read_posts_and_blocks_unknown_posts() {
        for url in [
            "https://auth.roblox.com/v2/login",
            "https://apis.roblox.com/oauth/v1/token",
            "https://apis.roblox.com/validate-machine",
            "https://assetdelivery.roblox.com/v3/assets/batch",
            "https://thumbnails.roblox.com/v1/batch",
            "https://users.roblox.com/v1/users",
            "https://apis.roblox.com/user-profile-api/v1/user/profiles/get-profiles",
            "https://apis.roblox.com/toolbox-service/v2/assets:search",
            "https://apis.roblox.com/game-passes/v1/game-passes:batchGet",
            "https://apis.roblox.com/game-passes/v1/game-passes:batchGetOwnership",
            "https://apis.roblox.com/asset-permissions-api/v1/assets/check-permissions",
            "https://develop.roblox.com/v1/universes/multiget",
        ] {
            assert!(!is_blocked_url(url.as_bytes()), "must not block {url}");
            assert!(
                is_allowed_post_url(url.as_bytes()),
                "must allow read/sign-in POST {url}"
            );
        }
        assert!(!is_blocked_url(
            b"https://apis.roblox.com/universes/v1/places/123/publish-status"
        ));
        for unknown_post in [
            "https://apis.roblox.com/some-future-upload-api/v1/create",
            "https://develop.roblox.com/v1/places/123",
            "https://ecsv2.roblox.com/studio/pbe",
            "https://apis.roblox.com/user-settings-api/v1/user-settings",
            "https://auth.roblox.com/v2/logout",
        ] {
            assert!(
                !is_allowed_post_url(unknown_post.as_bytes()),
                "must deny unlisted POST {unknown_post}"
            );
        }
    }

    #[test]
    fn get_and_head_never_blocked_while_mutating_requests_are() {
        assert_eq!(
            should_block_request(
                0,
                b"https://apis.roblox.com/assets/user-auth/v1/assets/95206881"
            ),
            None
        );
        assert_eq!(
            should_block_request(
                0,
                b"https://apis.roblox.com/universes/v1/places/95206881/publish-status"
            ),
            None
        );
        assert_eq!(
            should_block_request(
                0,
                b"https://apis.roblox.com/assets/user-auth/v1/operations/op-guid"
            ),
            None
        );
        assert_eq!(
            should_block_request(
                FLAG_POST,
                b"https://apis.roblox.com/assets/user-auth/v1/assets"
            ),
            Some("url")
        );
        assert_eq!(
            should_block_request(
                FLAG_POST | FLAG_MULTIPART,
                b"https://assetdelivery.roblox.com/v3/assets/batch"
            ),
            Some("multipart")
        );
        assert_eq!(
            should_block_request(
                FLAG_METHOD,
                b"https://apis.roblox.com/studio-user-settings/v1/user/studiodata/CloudEditKey_placeId0"
            ),
            Some("method")
        );
        assert!(should_block_request(FLAG_POST, b"https://ecsv2.roblox.com/studio/pbe").is_some());
        assert!(
            should_block_request(FLAG_POST, b"https://uploads.backtrace.rbx.com/post").is_some()
        );
    }

    #[test]
    fn a_publish_test_reaches_its_own_experience_only() {
        const PATCH: u8 = FLAG_METHOD | FLAG_PATCH;
        const PATCH_BODY: u8 = PATCH | FLAG_POST;
        let own = Own {
            universe: 12,
            place: 345,
        };
        let to = |flags, url: &str, own| {
            request(flags, format!("https://{url}").as_bytes())
                .is_some_and(|request| allowed(flags, &request, own))
        };
        const UPLOAD: u8 = PATCH_BODY | FLAG_MULTIPART;
        let upload = "apis.roblox.com/assets/user-auth/v1/assets/345";
        let config = "develop.roblox.com/v2/universes/12/configuration";
        let join = "gamejoin.roblox.com/v1/team-create";
        let commit = "apis.roblox.com/publish/v1/Scripts";
        let ask = "apis.roblox.com/team-create-service/v1/collaboration/join";
        let number = "apis.roblox.com/universe-history/places/345/asset-mappings";
        for (flags, url) in [
            (UPLOAD, upload),
            (PATCH_BODY, config),
            (FLAG_POST, "develop.roblox.com/v1/universes/12/deactivate"),
            (
                FLAG_POST,
                "apis.roblox.com/place-version-history-api/v1/345/version/7/notes",
            ),
            (FLAG_POST | FLAG_OWN_PLACE, join),
            (FLAG_POST | FLAG_MULTIPART | FLAG_OWN_PLACE, commit),
            (FLAG_POST | FLAG_OWN_UNIVERSE, ask),
            (FLAG_POST | FLAG_ONE_SCRIPT, number),
        ] {
            assert!(to(flags, url, own), "must reach {url}");
        }
        let form = |place: &str| {
            let head = "--b\r\nContent-Disposition: form-data; name=\"placeId\"\r\n\r\n";
            names(format!("{head}{place}\r\n--b--").as_bytes(), own)
        };
        assert_eq!(["345", "3456", "34"].map(form), [FLAG_OWN_PLACE, 0, 0]);
        let json = |body: &str| names(body.as_bytes(), own);
        assert_eq!(json("{\"placeId\":345}"), FLAG_OWN_PLACE);
        assert_eq!(
            json("{\"UniverseId\":12,\"UserId\":345}"),
            FLAG_OWN_UNIVERSE
        );
        assert_eq!(json("{\"placeId\":12,\"UniverseId\":345}"), 0);
        let scripts = |list: &str| json(&format!("{{\"instanceGuids\":[{list}]}}"));
        let lists = ["\"{A-1}\"", "\"{A}\",\"{B}\"", "", "null", "\"a word\""];
        assert_eq!(lists.map(scripts), [FLAG_ONE_SCRIPT, 0, 0, 0, 0]);
        assert_eq!(json("{\"instanceGuids\":[\"{A}\"],\"more\":1}"), 0);
        for (flags, url) in [
            (FLAG_METHOD, config), // PUT, DELETE and uploads
            (FLAG_METHOD | FLAG_POST, upload),
            (UPLOAD, config),
            (FLAG_POST, config),
            (FLAG_POST | FLAG_MULTIPART, upload),
            (FLAG_POST, join),
            (FLAG_POST | FLAG_MULTIPART, commit),
            (FLAG_POST | FLAG_OWN_PLACE, ask),
            (FLAG_POST, number),
            (
                FLAG_POST | FLAG_ONE_SCRIPT,
                "apis.roblox.com/universe-history/places/3456/asset-mappings",
            ),
            (
                FLAG_POST | FLAG_ONE_SCRIPT,
                "apis.roblox.com/universe-history/places/345/commits",
            ),
            (FLAG_POST | FLAG_OWN_UNIVERSE, join),
            (UPLOAD, "apis.roblox.com/assets/user-auth/v1/assets"),
            (UPLOAD, "apis.roblox.com/assets/user-auth/v1/assets/3456"),
            (
                UPLOAD,
                "apis.roblox.com/assets/user-auth/v1/assets/345/versions",
            ),
            (FLAG_POST, "data.roblox.com/data/upload.ashx?assetid=345"),
            (PATCH, "develop.roblox.com/v2/universes/123/configuration"),
            (FLAG_POST, "develop.roblox.com/v1/universes/12/activate"),
            (
                PATCH,
                "develop.roblox.com/v2/universes/12/permissions_batched",
            ),
            (FLAG_POST, "apis.roblox.com/universes/v1/universes/create"),
            (FLAG_POST, "apis.roblox.com/oauth/v1/token/revoke"),
            (FLAG_POST, "auth.roblox.com/v2/logout"),
        ] {
            assert!(!to(flags, url, own), "must not reach {url}");
        }
    }

    /// The hook as Studio's client calls it, method and body first and the address last, on one
    /// handle that is used again after every request.
    #[test]
    fn a_granted_request_grants_nothing_to_the_next_one() {
        static SENT: Mutex<String> = Mutex::new(String::new());
        unsafe extern "C" fn genuine(_: *mut c_void, option: u32, arg: usize) -> i32 {
            if option == CURLOPT_URL {
                let url = unsafe { CStr::from_ptr(arg as *const i8) };
                *SENT.lock().unwrap() = url.to_string_lossy().into_owned();
            }
            0
        }
        *OWN.lock().unwrap() = Some(Own {
            universe: 12,
            place: 345,
        });
        CURL_SETOPT.store(genuine as *const () as usize, Release);
        ISOLATED.store(true, Release);
        let send = |method: &CStr, body: Option<&CStr>, url: &CStr| {
            let set = |option, arg| unsafe { curl_setopt_hook(8 as *mut c_void, option, arg) };
            match body {
                Some(body) => set(CURLOPT_POSTFIELDS, body.as_ptr() as usize),
                None => set(CURLOPT_HTTPGET, 1),
            };
            set(CURLOPT_NOBODY, 0);
            set(CURLOPT_CUSTOMREQUEST, method.as_ptr() as usize);
            set(CURLOPT_URL, url.as_ptr() as usize);
            *SENT.lock().unwrap() == url.to_string_lossy()
        };
        let own = c"https://develop.roblox.com/v2/universes/12/configuration";
        let other = c"https://develop.roblox.com/v2/universes/13/configuration";
        let join = c"https://gamejoin.roblox.com/v1/team-create";
        assert!(send(c"PATCH", Some(c"{}"), own));
        assert!(!send(c"PATCH", Some(c"{}"), other));
        assert!(send(c"PATCH", Some(c"{}"), own));
        assert!(!send(c"DELETE", None, own));
        assert!(!send(c"PUT", Some(c"{}"), own));
        assert!(send(c"GET", None, other));
        assert!(send(c"POST", Some(c"{\"placeId\":345}"), join));
        assert!(!send(c"POST", Some(c"{\"placeId\":346}"), join));
        let create = c"https://apis.roblox.com/universes/v1/universes/create";
        assert!(!send(c"POST", Some(c"{}"), create));
        // The copy of saved data on this computer, with the method before or after the address.
        let copy = c"http://127.0.0.1:4711/v2/persistence/12";
        assert!(send(c"POST", Some(c"{}"), copy));
        assert!(send(c"POST", Some(c"{}"), c"http://localhost:44755"));
        assert!(send(
            c"POST",
            Some(c"{}"),
            c"http://localhost:44755/response"
        ));
        assert!(send(c"GET", None, copy));
        let delete = c"DELETE".as_ptr() as usize;
        unsafe { curl_setopt_hook(8 as *mut c_void, CURLOPT_CUSTOMREQUEST, delete) };
        assert_eq!(*SENT.lock().unwrap(), copy.to_string_lossy());
        assert!(!send(c"DELETE", None, own));
        let elsewhere = c"http://127.0.0.1:1@apis.roblox.com/v2/persistence/12";
        assert!(!send(c"POST", Some(c"{}"), elsewhere));
        ISOLATED.store(false, Release);
    }

    #[test]
    fn only_a_single_address_is_repeated() {
        assert!(is_service(host_of(b"https://users.roblox.com/v1/users")));
        assert!(!is_service(host_of(b"https://c0.rbxcdn.com/a.roblox.com")));
        assert!(!is_service(b"clientsettingscdn.roblox.com"));
        assert!(!is_service(host_of(b"https://notroblox.com")));
        let mut found = std::ptr::null_mut();
        let count = |mut at: *mut ADDRINFOA| {
            let mut n = 0;
            while !at.is_null() {
                (n, at) = (n + 1, unsafe { (*at).ai_next });
            }
            n
        };
        unsafe {
            let hints: ADDRINFOA = ADDRINFOA {
                ai_socktype: 1,
                ..std::mem::zeroed()
            };
            assert_eq!(
                look_up(
                    c"127.0.0.1".as_ptr().cast(),
                    c"443".as_ptr().cast(),
                    &hints,
                    &mut found
                ),
                0
            );
            assert_eq!(count(found), 1);
            repeat(found);
            assert_eq!(count(found), TRIES);
            repeat(found);
            assert_eq!(count(found), TRIES);
            forget(found);
            forget(std::ptr::null());
        }
    }

    #[test]
    fn blocks_only_builtin_ota_plugin_urls() {
        assert!(is_ota_plugin_url(
            b"https://setup.rbxcdn.com/plugins/Assistant/aa69ab93-8659-4d89-9751-a738192710b8.rbxm"
        ));
        for url in [
            "https://assetdelivery.roblox.com/v1/asset/?id=123",
            "https://apis.roblox.com/toolbox-service/v2/assets:search",
            "https://develop.roblox.com/v1/plugins?pluginIds=123",
        ] {
            assert!(!is_ota_plugin_url(url.as_bytes()), "must allow {url}");
        }
    }
}
