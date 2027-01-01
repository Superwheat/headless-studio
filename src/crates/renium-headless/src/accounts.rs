//! Who is signed in to Studio here. It keeps the sign-in of each account under names that end in the
//! user's number, among the credentials of Windows, and a note of the one that it uses. An engine
//! that is told of another works with that one instead (signin.rs of the backend). Only numbers and
//! names are read here, never a sign-in.
use renium_headless::first_answers::{text, wide};
use serde_json::{Map, Value};
use std::ptr::null_mut;
use std::slice::from_raw_parts;
use windows_sys::Win32::Security::Credentials::*;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};

const SAVED: &str = "https://www.roblox.com:RobloxStudioAuth";
/// When the sign-in of a user runs out. It is there as long as the sign-in is.
const EXPIRES: &str = "expiresAtSecSinceEpoch";

/// Everybody who is signed in: the number, the name, and whether Studio uses this one when it is not
/// told of any.
pub fn all() -> Vec<(u64, String, bool)> {
    let names = names();
    let (used, mut found, mut count) = (used(), null_mut(), 0);
    let from = format!("{SAVED}{EXPIRES}");
    let mut all = Vec::new();
    // SAFETY: a text that ends in a zero; the names of what is found are read before it is freed.
    unsafe {
        if CredEnumerateW(
            wide(&format!("{from}*")).as_ptr(),
            0,
            &mut count,
            &mut found,
        ) != 0
        {
            for one in from_raw_parts(found, count as usize) {
                let name = text((**one).TargetName);
                let id = name.get(from.len()..).and_then(|id| id.parse::<u64>().ok());
                let Some(id) = id else {
                    continue;
                };
                let name = names[id.to_string()]["username"].as_str();
                let name = name.map_or_else(|| id.to_string(), str::to_owned);
                all.push((id, name, Some(id) == used));
            }
            CredFree(found.cast());
        }
    }
    all
}

/// Whom Studio uses.
fn used() -> Option<u64> {
    let mut found = null_mut();
    let name = wide(&format!("{SAVED}userid"));
    // SAFETY: as above, and the value is as long as it says.
    unsafe {
        if CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) == 0 {
            return None;
        }
        let one = &*found;
        let user = from_raw_parts(one.CredentialBlob, one.CredentialBlobSize as usize);
        let user = String::from_utf8_lossy(user).parse().ok();
        CredFree(found.cast());
        user
    }
}

/// Studio's list of who has signed in, by the user's number: `{"1":{"username":...}};{"2":...}`.
fn names() -> Value {
    let key = wide(r"Software\Roblox\RobloxStudio\LoggedInUsersStore\https:\www.roblox.com");
    let value = wide("users");
    let mut said = vec![0u16; 64 << 10];
    let mut size = size_of_val(&said[..]) as u32;
    // SAFETY: texts that end in a zero, and a buffer with its length.
    let error = unsafe {
        let to = said.as_mut_ptr().cast();
        let (at, kind) = (HKEY_CURRENT_USER, RRF_RT_REG_SZ);
        RegGetValueW(
            at,
            key.as_ptr(),
            value.as_ptr(),
            kind,
            null_mut(),
            to,
            &mut size,
        )
    };
    let said = match error {
        // SAFETY: a text that ends in a zero.
        0 => unsafe { text(said.as_ptr()) },
        _ => String::new(),
    };
    let users = said
        .split(';')
        .filter_map(|one| serde_json::from_str::<Map<_, _>>(one).ok());
    users.flatten().collect()
}
