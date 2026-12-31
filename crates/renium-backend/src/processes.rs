//! One list of the running programs for the engine's start.
//!
//! On its way to a place Studio looks seven times, on its main thread, for other engines of its
//! name, and lists every program of the PC each time: 20 ms with a thousand of them. Another engine
//! of Renium that starts meanwhile waits for `signin`'s turn, so until this one is signed in a list
//! serves for `AGE`. Another thread reads the first one before Studio asks.
use crate::iat::{Redirect, redirect};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
use windows_sys::Win32::System::Threading::CreateEventW;

const AGE: Duration = Duration::from_secs(2);

type List = Arc<Vec<PROCESSENTRY32>>;

#[derive(Default)]
struct State {
    list: Option<(Instant, List)>,
    /// The handles given out, each with its list and the next program of it.
    walks: Vec<(usize, List, usize)>,
    over: bool,
}

impl State {
    fn list(&mut self) -> Option<List> {
        if self.over {
            return None;
        }
        if self.list.as_ref().is_none_or(|(at, _)| at.elapsed() > AGE) {
            self.list = Some((Instant::now(), Arc::new(read())));
        }
        self.list.as_ref().map(|(_, list)| list.clone())
    }
}

static STATE: std::sync::LazyLock<Mutex<State>> = std::sync::LazyLock::new(Mutex::default);

/// # Safety
/// `host` must be the mapped image of the engine.
pub unsafe fn install(host: *const u8) {
    if !crate::speed::Speed::ProcessList.on() {
        return;
    }
    // The list comes last: without it the other two only pass their calls on.
    let done = [
        ("Process32First", first as *const () as usize),
        ("Process32Next", next as *const () as usize),
        ("CreateToolhelp32Snapshot", snapshot as *const () as usize),
    ]
    .into_iter()
    .all(|(symbol, hook)| {
        // SAFETY: caller contract; the hooks have the imports' signatures.
        let done = unsafe { redirect(host, "KERNEL32.dll", symbol, hook) };
        matches!(done, Ok(Redirect::Done(_)))
    });
    if done {
        std::thread::spawn(|| STATE.lock().unwrap().list().is_some());
    } else {
        crate::trace::line(format_args!("processes: every list is a new one"));
    }
}

/// The engine is signed in: from here every list is a new one.
pub fn over() {
    let mut state = STATE.lock().unwrap();
    (state.list, state.over) = (None, true);
}

fn read() -> Vec<PROCESSENTRY32> {
    let mut list = Vec::new();
    let mut entry = PROCESSENTRY32 {
        dwSize: size_of::<PROCESSENTRY32>() as u32,
        ..Default::default()
    };
    // SAFETY: a snapshot of this call's own, and an entry of the size it names.
    unsafe {
        let all = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if all != INVALID_HANDLE_VALUE {
            let mut more = Process32First(all, &mut entry);
            while more != 0 {
                list.push(entry);
                more = Process32Next(all, &mut entry);
            }
            CloseHandle(all);
        }
    }
    list
}

unsafe extern "system" fn snapshot(flags: u32, pid: u32) -> HANDLE {
    let mut state = STATE.lock().unwrap();
    let list = (flags == TH32CS_SNAPPROCESS)
        .then(|| state.list())
        .flatten();
    let list = list.filter(|list| !list.is_empty());
    // SAFETY: the engine's own call, or a handle of its own that it can close as one.
    let handle = unsafe {
        match list {
            Some(_) => CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()),
            None => CreateToolhelp32Snapshot(flags, pid),
        }
    };
    // The engine closes a handle without a word here, and Windows gives its number again.
    state.walks.retain(|w| w.0 != handle as usize);
    if let Some(list) = list {
        state.walks.push((handle as usize, list, 0));
    }
    handle
}

/// The next program of a list given out here, or `None` for a handle of Windows.
unsafe fn step(handle: HANDLE, entry: *mut PROCESSENTRY32, again: bool) -> Option<i32> {
    let mut state = STATE.lock().unwrap();
    let at = state.walks.iter().position(|w| w.0 == handle as usize)?;
    let (_, list, next) = &mut state.walks[at];
    if again {
        *next = 0;
    }
    let found = list.get(*next).copied();
    *next += 1;
    match found {
        // SAFETY: the engine's entry has the size it was built with, which `read` uses too.
        Some(program) => unsafe { *entry = program },
        None => drop(state.walks.swap_remove(at)),
    }
    Some(found.is_some().into())
}

unsafe extern "system" fn first(handle: HANDLE, entry: *mut PROCESSENTRY32) -> i32 {
    // SAFETY: the engine's own call.
    unsafe { step(handle, entry, true).unwrap_or_else(|| Process32First(handle, entry)) }
}

unsafe extern "system" fn next(handle: HANDLE, entry: *mut PROCESSENTRY32) -> i32 {
    // SAFETY: the engine's own call.
    unsafe { step(handle, entry, false).unwrap_or_else(|| Process32Next(handle, entry)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_list_serves_until_the_sign_in_is_over() {
        let mut entry = PROCESSENTRY32 {
            dwSize: size_of::<PROCESSENTRY32>() as u32,
            ..Default::default()
        };
        unsafe {
            let handles = [(); 2].map(|_| snapshot(TH32CS_SNAPPROCESS, 0));
            {
                let state = STATE.lock().unwrap();
                assert!(Arc::ptr_eq(&state.walks[0].1, &state.walks[1].1));
            }
            for handle in handles {
                let mut mine = 0;
                let mut more = first(handle, &mut entry);
                while more != 0 {
                    mine += u32::from(entry.th32ProcessID == std::process::id());
                    more = next(handle, &mut entry);
                }
                CloseHandle(handle);
                assert_eq!(mine, 1);
            }
            assert!(STATE.lock().unwrap().walks.is_empty());
            over();
            let handle = snapshot(TH32CS_SNAPPROCESS, 0);
            assert!(STATE.lock().unwrap().walks.is_empty());
            assert_ne!(first(handle, &mut entry), 0);
            CloseHandle(handle);
        }
    }
}
