//! What `team_changes.luau` cannot do itself.
use super::*;
use std::time::{Duration, Instant};

/// The attributes of each instance that were set lately, and when. None before Team Create has begun.
type Changed = HashMap<usize, HashMap<Box<[u8]>, Instant>>;
static ATTRIBUTES: Mutex<Option<Changed>> = Mutex::new(None);

pub(super) fn attribute(inst: usize, name: &[u8]) {
    let mut watched = ATTRIBUTES.lock().unwrap();
    let Some(changed) = watched.as_mut() else {
        return;
    };
    // A test can set some all the time.
    if changed.len() == changed.capacity() && heard()[0] < Duration::from_secs(2) {
        changed.retain(|_, names| {
            names.retain(|_, at| at.elapsed() < Duration::from_secs(10));
            !names.is_empty()
        });
    }
    let names = changed.entry(inst).or_default();
    match names.get_mut(name) {
        Some(at) => *at = Instant::now(),
        None => _ = names.insert(name.into(), Instant::now()),
    }
}

/// See `sockets::heard`, or nothing where nobody can tell.
fn heard() -> [Duration; 2] {
    crate::sockets::heard().unwrap_or_default()
}

/// `heard()`: the same in seconds.
pub(super) unsafe extern "C-unwind" fn lua_heard(l: L) -> c_int {
    for time in heard() {
        unsafe { (api().pushnumber)(l, time.as_secs_f64()) };
    }
    2
}

/// `watchAttributes()`: whether [`attribute`] is told of them.
pub(super) unsafe extern "C-unwind" fn watch(l: L) -> c_int {
    let told = ATTRIBUTE_CHANGED.load(Acquire) != 0;
    *ATTRIBUTES.lock().unwrap() = told.then(Changed::new);
    unsafe { (api().pushboolean)(l, told.into()) };
    1
}

/// `attributed(instance, seconds)`: the attributes of it that were set in the last `seconds`, one per
/// line; `attributed()`: whether any were lately.
pub(super) unsafe extern "C-unwind" fn attributed(l: L) -> c_int {
    let s = S(l);
    if s.top() == 0 {
        let any = (ATTRIBUTES.lock().unwrap().as_ref()).is_some_and(|c| !c.is_empty());
        unsafe { (api().pushboolean)(l, any.into()) };
        return 1;
    }
    // SAFETY: an Instance userdata holds its shared_ptr.
    let inst = unsafe { *((api().topointer)(l, 1) as *const usize) };
    let since = s.number(2);
    let mut lines = Vec::new();
    if let Some(names) = (ATTRIBUTES.lock().unwrap().as_ref()).and_then(|c| c.get(&inst)) {
        for (name, at) in names {
            if at.elapsed().as_secs_f64() < since {
                lines.push(&**name);
            }
        }
        let lines = lines.join(&b'\n');
        s.str(&String::from_utf8_lossy(&lines));
        return 1;
    }
    0
}

/// `keepChanges(bytes)`: into the file where the driver looks for them.
pub(super) unsafe extern "C-unwind" fn keep(l: L) -> c_int {
    if let Some(logs) = std::env::var_os("RENIUM_HEADLESS_LOGS") {
        let file = std::path::Path::new(&logs).with_file_name(renium_ipc::TEAM_CHANGES);
        if let Err(e) = std::fs::write(&file, bytes(S(l), 1)) {
            line(format_args!("team changes: {}: {e}", file.display()));
        }
    }
    0
}
