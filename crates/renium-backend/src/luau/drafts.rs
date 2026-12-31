//! DraftsWidget/TestRunner/main.connectToDraftsService, scoped to an open Drafts dock.
use super::*;
use renium_ipc::{Draft, DraftStatus, Message};

const SCRIPTS: &CStr = c"renium.draftScripts";
const SESSION: &CStr = c"renium.draftSession";

fn read(s: S, script: c_int, code: Option<c_int>) -> (Draft, String) {
    let code = code.unwrap_or_else(|| {
        s.method(s.service(c"DraftsService"), c"GetDraftStatus", 1, |s| {
            s.dup(script);
            1
        })
    });
    let status = match s.text(s.field(code, c"Name")).as_deref() {
        Some("DraftCommitted") => DraftStatus::Committed,
        Some("ScriptRemoved") => DraftStatus::ScriptRemoved,
        _ if s.kind(s.field(script, c"Parent")) == T_NIL => DraftStatus::ScriptRemoved,
        Some("DraftOutdated") => DraftStatus::Outdated,
        _ => DraftStatus::Ok,
    };
    let name = s.text(s.field(script, c"Name")).unwrap_or_default();
    (
        Draft {
            id: id_of(s, script),
            status,
        },
        name,
    )
}

fn update(s: S, token: u64, script: c_int, code: Option<c_int>) {
    let (d, name) = read(s, script, code);
    send(0, Message::DraftChanged(token, d.id, Some(d.status), &name));
}

fn disconnect(s: S, pair: c_int) {
    for key in [c"Name", c"AncestryChanged"] {
        s.method(s.field(pair, key), c"Disconnect", 0, |_| 0);
        s.pop(1);
    }
}

fn session(s: S) -> Option<(u64, c_int)> {
    let token = s.number(GLOBALS - 1) as u64;
    (token == s.number(s.field(REGISTRY, SESSION)) as u64)
        .then(|| (token, s.field(REGISTRY, SCRIPTS)))
}

fn watched(s: S, map: c_int, script: c_int) -> bool {
    s.dup(script);
    unsafe { (api().rawget)(s.0, map) };
    s.kind(-1) != T_NIL
}

unsafe extern "C-unwind" fn script_changed(l: L) -> c_int {
    let s = S(l);
    if let Some((token, map)) = session(s) {
        let script = s.dup(GLOBALS - 2);
        if watched(s, map, script) {
            update(s, token, script, None);
        }
    }
    0
}

fn subscribe(s: S, signal: c_int, callback: CFn, token: u64, script: Option<c_int>) {
    s.method(signal, c"Connect", 1, |s| {
        s.int(token as i64);
        if let Some(idx) = script {
            s.dup(idx);
        }
        let count = if script.is_some() { 2 } else { 1 };
        unsafe { (api().pushcclosurek)(s.0, callback, c"draft".as_ptr(), count, std::ptr::null()) };
        1
    });
}

fn bind(s: S, token: u64, script: c_int, map: c_int) {
    s.dup(script);
    unsafe { (api().createtable)(s.0, 0, 2) };
    let pair = s.top();
    let name = s.method(script, c"GetPropertyChangedSignal", 1, |s| {
        s.str("Name");
        1
    });
    let parent = s.field(script, c"AncestryChanged");
    for (signal, key) in [(name, c"Name"), (parent, c"AncestryChanged")] {
        subscribe(s, signal, script_changed, token, Some(script));
        s.set(pair, key);
    }
    s.truncate(pair);
    unsafe { (api().rawset)(s.0, map) };
}

unsafe extern "C-unwind" fn added(l: L) -> c_int {
    let s = S(l);
    if let Some((token, map)) = session(s) {
        if !watched(s, map, 1) {
            bind(s, token, 1, map);
        }
        update(s, token, 1, None);
    }
    0
}

unsafe extern "C-unwind" fn removed(l: L) -> c_int {
    let s = S(l);
    if let Some((token, map)) = session(s) {
        if watched(s, map, 1) {
            disconnect(s, s.top());
            s.dup(1);
            unsafe {
                (api().pushnil)(l);
                (api().rawset)(l, map)
            };
        }
        send(0, Message::DraftChanged(token, id_of(s, 1), None, ""));
    }
    0
}

unsafe extern "C-unwind" fn changed(l: L) -> c_int {
    let s = S(l);
    // UpdateStatusChanged and CommitStatusChanged supply the status directly.
    let code = (s.top() >= 2).then_some(2);
    if let Some((token, map)) = session(s)
        && watched(s, map, 1)
    {
        update(s, token, 1, code);
    }
    0
}

pub(super) unsafe extern "C-unwind" fn watch(t: L) -> c_int {
    let hooks: [(&CStr, &CStr, CFn); 5] = [
        (c"renium.draftAdded", c"DraftAdded", added),
        (c"renium.draftRemoved", c"DraftRemoved", removed),
        (c"renium.draftStatus", c"DraftStatusChanged", changed),
        (c"renium.draftUpdate", c"UpdateStatusChanged", changed),
        (c"renium.draftCommit", c"CommitStatusChanged", changed),
    ];
    let s = S(t);
    let request = s.number(1) as u64;
    let token = s.number(2) as u64;
    emulation::disconnect(s, &hooks.map(|(slot, _, _)| slot));
    s.int(token as i64);
    s.set(REGISTRY, SESSION);
    let old = s.field(REGISTRY, SCRIPTS);
    if s.kind(old) != T_NIL {
        unsafe { (api().pushnil)(t) };
        while unsafe { (api().next)(t, old) } != 0 {
            disconnect(s, s.top());
            s.pop(1);
        }
    }
    if token == 0 {
        unsafe { (api().pushnil)(t) };
        s.set(REGISTRY, SCRIPTS);
        return 0;
    }
    let count = unsafe { (api().objlen)(t, 3) };
    unsafe { (api().createtable)(t, 0, count) };
    let map = s.top();
    s.dup(map);
    s.set(REGISTRY, SCRIPTS);
    let service = s.service(c"DraftsService");
    for (slot, signal, callback) in hooks {
        subscribe(s, s.field(service, signal), callback, token, None);
        s.set(REGISTRY, slot);
        s.truncate(service);
    }
    let mut rows = Vec::with_capacity(count as usize);
    for i in 1..=count {
        unsafe { (api().rawgeti)(t, 3, i) };
        let script = s.top();
        bind(s, token, script, map);
        rows.push(read(s, script, None));
        s.truncate(service);
    }
    send(request, Message::DraftSnapshot(rows.into()));
    0
}
