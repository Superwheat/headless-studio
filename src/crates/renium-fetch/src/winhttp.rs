//! Windows' own HTTP: it knows the proxy of this PC and trusts what Windows trusts, such as the
//! certificate of a virus scanner that looks into connections.
use super::NoAnswer;
use anyhow::{Context, Result, anyhow};
use std::{ffi::c_void, io, ptr::null};
use windows_sys::{
    Win32::{
        Networking::WinHttp::*,
        System::{
            Diagnostics::Debug::{
                FORMAT_MESSAGE_FROM_HMODULE, FORMAT_MESSAGE_IGNORE_INSERTS, FormatMessageW,
            },
            LibraryLoader::GetModuleHandleW,
        },
    },
    w,
};

struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: closes the handle this value owns.
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn handle(raw: *mut c_void) -> io::Result<Handle> {
    ok(!raw.is_null() as i32).map(|()| Handle(raw))
}

fn ok(success: i32) -> io::Result<()> {
    (success != 0)
        .then_some(())
        .ok_or_else(io::Error::last_os_error)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Closes the request first, then what it was made from.
pub struct Body(Handle, #[allow(dead_code)] [Handle; 2]);

impl io::Read for Body {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut n = 0;
        let size = buf.len().min(u32::MAX as usize) as u32;
        // SAFETY: writes at most `size` bytes into `buf`.
        ok(unsafe { WinHttpReadData(self.0.0, buf.as_mut_ptr().cast(), size, &mut n) })?;
        Ok(n as usize)
    }
}

/// The status and body of `url`, from byte `from` on.
pub fn get(url: &str, from: u64) -> Result<(u16, Body)> {
    let (scheme, rest) = url.split_once("://").context("no address")?;
    let (host, path) = rest.split_at(rest.find('/').context("no address")?);
    let secure = scheme == "https";
    let (host, port) = match host.split_once(':') {
        Some((host, port)) => (host, port.parse()?),
        None => (host, if secure { 443 } else { 80 }),
    };
    ask(host, port, secure, path, from)
        .map_err(|e| anyhow!(NoAnswer(url.into())).context(words(&e)))
}

/// The sentence of an error in the language of Windows. Those of WinHTTP stand in its own library,
/// where the system does not look.
fn words(e: &io::Error) -> String {
    let Some(code @ 12000..13000) = e.raw_os_error() else {
        return e.to_string();
    };
    let mut text = [0; 512];
    // SAFETY: the library is loaded, it holds the functions above; `text` is as long as told.
    let n = unsafe {
        FormatMessageW(
            FORMAT_MESSAGE_FROM_HMODULE | FORMAT_MESSAGE_IGNORE_INSERTS,
            GetModuleHandleW(w!("winhttp.dll")),
            code as u32,
            0,
            text.as_mut_ptr(),
            text.len() as u32,
            null(),
        )
    };
    let text = String::from_utf16_lossy(&text[..n as usize]);
    format!("{} ({code})", text.trim()).trim_start().to_owned()
}

fn ask(host: &str, port: u16, secure: bool, path: &str, from: u64) -> io::Result<(u16, Body)> {
    let session =
        super::proxy::session("Headless Studio", host, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY);
    // SAFETY: terminated strings and numbers that live through each call; each handle is checked.
    unsafe {
        let session = handle(session)?;
        ok(WinHttpSetTimeouts(
            session.0, 15_000, 15_000, 30_000, 30_000,
        ))?;
        let server = handle(WinHttpConnect(session.0, wide(host).as_ptr(), port, 0))?;
        let request = handle(WinHttpOpenRequest(
            server.0,
            null(),
            wide(path).as_ptr(),
            null(),
            null(),
            null(),
            if secure { WINHTTP_FLAG_SECURE } else { 0 },
        ))?;
        super::proxy::sign_in(request.0, host);
        let range = wide(&format!("Range: bytes={from}-"));
        let range = if from > 0 { range.as_ptr() } else { null() };
        let len = if from > 0 { u32::MAX } else { 0 };
        ok(WinHttpSendRequest(request.0, range, len, null(), 0, 0, 0))?;
        ok(WinHttpReceiveResponse(request.0, std::ptr::null_mut()))?;
        let (mut status, mut size) = (0u32, 4);
        ok(WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&raw mut status).cast(),
            &mut size,
            std::ptr::null_mut(),
        ))?;
        Ok((status as u16, Body(request, [server, session])))
    }
}
