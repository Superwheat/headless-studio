//! The way out of this computer. Studio goes by the environment alone, as curl does, and WinHTTP by
//! what Windows is set to. Where only one of the two leads out, both take it.
use percent_encoding::percent_decode_str;
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{Foundation::GlobalFree, Networking::WinHttp::*};

#[derive(Debug, PartialEq)]
enum Way {
    Windows,
    /// `host:port` of the proxy that the environment names, and the `name:password` for it.
    Proxy(String, Option<String>),
    /// The environment names one that WinHTTP cannot use.
    Studio,
}

/// `value` finds a variable of the environment, however it is written.
fn way(host: &str, value: impl Fn(&str) -> Option<String>) -> Way {
    let value = |name| value(name).filter(|v| !v.is_empty());
    let Some(proxy) = value("https_proxy").or_else(|| value("all_proxy")) else {
        return Way::Windows;
    };
    let without = value("no_proxy").unwrap_or_default();
    let mut without = without.split([',', ' ']).filter(|name| !name.is_empty());
    if without.any(|name| {
        let name = name.trim_start_matches('.');
        name == "*" || host == name || host.ends_with(&format!(".{name}"))
    }) {
        return Way::Windows;
    }
    let (scheme, at) = proxy.split_once("://").unwrap_or(("http", &proxy));
    if !scheme.eq_ignore_ascii_case("http") {
        return Way::Studio;
    }
    let (login, at) = at
        .rsplit_once('@')
        .map_or((None, at), |(login, at)| (Some(login), at));
    let at = at.split('/').next().unwrap_or_default();
    let port = at
        .rsplit_once(':')
        .is_some_and(|(_, p)| p.parse::<u16>().is_ok());
    let at = if port {
        at.into()
    } else {
        format!("{at}:1080")
    };
    Way::Proxy(at, login.map(Into::into))
}

fn way_to(host: &str) -> Way {
    way(host, |name| std::env::var(name).ok())
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// A session of WinHTTP for `host`, by the proxy of the environment or else with `access`. Null
/// where only Studio knows the way.
pub fn session(agent: &str, host: &str, access: u32) -> *mut c_void {
    match way_to(host) {
        Way::Windows => open(agent, access, None),
        Way::Proxy(at, _) => through(agent, &at),
        Way::Studio => null_mut(),
    }
}

/// Gives a request to `host` the name and password that the environment has for its proxy.
///
/// # Safety
/// A request of WinHTTP's that is not sent yet, or null.
pub unsafe fn sign_in(request: *mut c_void, host: &str) {
    if let Way::Proxy(_, Some(login)) = way_to(host) {
        let (name, password) = login.split_once(':').unwrap_or((&login, ""));
        let [name, password] =
            [name, password].map(|text| wide(&percent_decode_str(text).decode_utf8_lossy()));
        let (proxy, basic) = (WINHTTP_AUTH_TARGET_PROXY, WINHTTP_AUTH_SCHEME_BASIC);
        let (name, password) = (name.as_ptr(), password.as_ptr());
        // SAFETY: both texts end in a zero, and WinHTTP copies them.
        unsafe { WinHttpSetCredentials(request, proxy, basic, name, password, null_mut()) };
    }
}

/// A session of WinHTTP by the proxy at `host:port`.
pub fn through(agent: &str, at: &str) -> *mut c_void {
    open(agent, WINHTTP_ACCESS_TYPE_NAMED_PROXY, Some(at))
}

fn open(agent: &str, access: u32, proxy: Option<&str>) -> *mut c_void {
    let texts = [Some(agent).filter(|name| !name.is_empty()), proxy].map(|text| text.map(wide));
    let [agent, proxy] = [0, 1].map(|i| texts[i].as_ref().map_or(null(), |text| text.as_ptr()));
    // SAFETY: each text ends in a zero, or is none.
    unsafe { WinHttpOpen(agent, access, proxy, null(), 0) }
}

/// `host:port` of the proxy that Windows' settings name for `url`, whose host is `host`. None where
/// the environment names one. With `look` it can also be one that only the network announces (WPAD), if the
/// settings let Windows look for that. This takes seconds.
pub fn of_windows(url: &str, host: &str, look: bool) -> Option<String> {
    if way_to(host) != Way::Windows {
        return None;
    }
    // SAFETY: plain numbers and pointers, for which zeros are fine. What WinHTTP hands out is ours to
    // free, and read before that.
    unsafe {
        let mut set: WINHTTP_CURRENT_USER_IE_PROXY_CONFIG = std::mem::zeroed();
        if WinHttpGetIEProxyConfigForCurrentUser(&mut set) == 0 {
            return None;
        }
        taken(set.lpszProxyBypass);
        let (script, named) = (taken(set.lpszAutoConfigUrl), taken(set.lpszProxy));
        let look = look && set.fAutoDetect != 0;
        if script.is_none() && !look {
            return listed(&named?);
        }
        let session = open("Renium", WINHTTP_ACCESS_TYPE_NO_PROXY, None);
        WinHttpSetTimeouts(session, 2000, 2000, 2000, 2000);
        let (script, url) = (script.map(|script| wide(&script)), wide(url));
        let mut ask: WINHTTP_AUTOPROXY_OPTIONS = std::mem::zeroed();
        if look {
            ask.dwFlags = WINHTTP_AUTOPROXY_AUTO_DETECT;
            ask.dwAutoDetectFlags = WINHTTP_AUTO_DETECT_TYPE_DHCP | WINHTTP_AUTO_DETECT_TYPE_DNS_A;
        }
        if let Some(script) = &script {
            ask.dwFlags |= WINHTTP_AUTOPROXY_CONFIG_URL;
            ask.lpszAutoConfigUrl = script.as_ptr();
        }
        ask.fAutoLogonIfChallenged = 1;
        let mut told: WINHTTP_PROXY_INFO = std::mem::zeroed();
        let ok = WinHttpGetProxyForUrl(session, url.as_ptr(), &mut ask, &mut told);
        WinHttpCloseHandle(session);
        if ok == 0 {
            return listed(&named?);
        }
        taken(told.lpszProxyBypass);
        listed(&taken(told.lpszProxy)?)
    }
}

/// # Safety
/// A text of WinHTTP's that ends in a zero, or null. It is freed.
unsafe fn taken(text: *mut u16) -> Option<String> {
    if text.is_null() {
        return None;
    }
    // SAFETY: the caller's promise.
    unsafe {
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        let own = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        GlobalFree(text.cast());
        Some(own)
    }
}

/// The one for https in a list such as `a:80` or `http=a:80;https=b:81`.
fn listed(list: &str) -> Option<String> {
    let all = || list.split([';', ' ']).filter(|one| !one.is_empty());
    let one = all()
        .find_map(|one| one.strip_prefix("https="))
        .or_else(|| all().find(|one| !one.contains('=')))?;
    let at = one.split_once("://").map_or(one, |(_, at)| at);
    let at = at.trim_end_matches('/');
    let port = at
        .rsplit_once(':')
        .is_some_and(|(_, p)| p.parse::<u16>().is_ok());
    Some(if port { at.into() } else { format!("{at}:80") })
}

#[test]
fn the_environment_goes_first() {
    let of = |set: &[(&str, &str)]| {
        way("apis.roblox.com", |name| {
            let found = set.iter().find(|(n, _)| *n == name);
            found.map(|(_, value)| (*value).into())
        })
    };
    let proxy = |at: &str| Way::Proxy(at.into(), None);
    assert_eq!(of(&[]), Way::Windows);
    assert_eq!(of(&[("https_proxy", "")]), Way::Windows);
    assert_eq!(of(&[("https_proxy", "http://a:3128/")]), proxy("a:3128"));
    assert_eq!(of(&[("all_proxy", "a")]), proxy("a:1080"));
    assert_eq!(of(&[("all_proxy", "[::1]:80")]), proxy("[::1]:80"));
    let both = [("all_proxy", "socks5://a:1"), ("https_proxy", "HTTP://b:2")];
    assert_eq!(of(&both), proxy("b:2"));
    assert_eq!(of(&both[..1]), Way::Studio);
    let login = |login: &str| Way::Proxy("a:3128".into(), Some(login.into()));
    for text in ["me:p%40ss", "me:p/a@ss", "me"] {
        let url = format!("http://{text}@a:3128/");
        assert_eq!(of(&[("https_proxy", &url)]), login(text));
    }
    for (without, way) in [
        ("*", Way::Windows),
        ("localhost, .roblox.com", Way::Windows),
        ("oblox.com,example.com", proxy("a:1")),
    ] {
        assert_eq!(of(&[("https_proxy", "a:1"), ("no_proxy", without)]), way);
    }
}

#[test]
fn a_list_of_windows_has_one_for_https() {
    let of = |list| listed(list).unwrap_or_default();
    assert_eq!(of("127.0.0.1:7890"), "127.0.0.1:7890");
    assert_eq!(of("http=a:1;https=b:2;socks=c:3"), "b:2");
    assert_eq!(of("http://proxy.example.com"), "proxy.example.com:80");
    assert_eq!(of("a:1;b:2"), "a:1");
    assert_eq!(of("http=a:1"), "");
}
