//! RigFunctions.MakeExportVersion. Rebuild only on a dirty one-second interval.
use super::*;
use crate::luau::avatar_preview::{translation, vector};

fn folder(s: S, owner: c_int, key: &str) -> c_int {
    let child = named(s, "Folder", key);
    parent(s, child, owner);
    child
}

fn head(s: S, folder: c_int, r6: c_int, artist: c_int) {
    let Some(part) = character_part(s, r6, "Head", false) else {
        return;
    };
    let mesh = special_mesh(s, part);
    if s.kind(mesh) == T_NIL {
        return;
    }
    let Some(source) = character_part(s, artist, "Head", false) else {
        return;
    };
    let clone = s.method(mesh, c"Clone", 1, |_| 0);
    s.method(clone, c"ClearAllChildren", 0, |_| 0);
    each(s, s.method(source, c"GetChildren", 1, |_| 0), |child| {
        if is_a(s, child, "ValueBase") {
            parent(s, s.method(child, c"Clone", 1, |_| 0), clone);
        } else if is_a(s, child, "Attachment") {
            let value = named(s, "Vector3Value", &name(s, child));
            s.field(child, c"Position");
            s.set(value, c"Value");
            parent(s, value, clone);
        }
    });
    parent(s, clone, folder);
}

fn populate(s: S, group: c_int, package: c_int) {
    s.method(package, c"ClearAllChildren", 0, |_| 0);
    let artist = find(s, group, "R15ArtistIntent");
    let fixed = find(s, group, "R15Fixed");
    let r6 = find(s, group, "R6");
    if [artist, fixed, r6]
        .into_iter()
        .any(|rig| s.kind(rig) == T_NIL)
    {
        return;
    }
    let rigs = [("R15ArtistIntent", artist), ("R15Fixed", fixed)].map(|(key, rig)| {
        let root = vector(s, s.field(rig, c"HumanoidRootPart"), c"Position");
        s.pop(1);
        (key, rig, root)
    });
    for (limb, parts) in LIMBS {
        let container = folder(s, package, limb);
        for (key, rig, root) in rigs {
            let output = folder(s, container, key);
            for part in parts {
                let item = find(s, rig, part);
                if s.kind(item) != T_NIL {
                    let clone = s.method(item, c"Clone", 1, |_| 0);
                    let pos = vector(s, item, c"Position");
                    translation(s, std::array::from_fn(|i| pos[i] - root[i]));
                    s.set(clone, c"CFrame");
                    parent(s, clone, output);
                }
                s.truncate(output);
            }
            s.truncate(container);
        }
        let output = folder(s, container, "R6");
        if limb == "Head" {
            head(s, output, r6, artist);
        } else if let Some(mesh) = character_part(s, r6, limb, true) {
            parent(s, s.method(mesh, c"Clone", 1, |_| 0), output);
        }
        s.truncate(r6);
    }
}

// One shared upvalue owns the connections for this export model only.
const STATE: c_int = GLOBALS - 1;

fn callback(s: S, state: c_int, f: CFn) {
    s.dup(state);
    unsafe { (api().pushcclosurek)(s.0, f, c"AvatarExport".as_ptr(), 1, std::ptr::null()) };
}

fn watch(s: S, state: c_int, item: c_int, signal: &CStr, handler: &CStr) {
    let base = s.top();
    let sig = s.field(item, signal);
    s.int(i64::from(unsafe { (api().objlen)(s.0, state) }) + 1);
    s.method(sig, c"Connect", 1, |s| {
        s.field(state, handler);
        1
    });
    unsafe { (api().rawset)(s.0, state) };
    s.truncate(base);
}

unsafe extern "C-unwind" fn release(l: L) -> c_int {
    let s = S(l);
    each(s, s.dup(STATE), |link| {
        s.method(link, c"Disconnect", 0, |_| 0);
    });
    s.call_global(c"table", c"clear", 0, |s| {
        s.dup(STATE);
        1
    });
    0
}

unsafe extern "C-unwind" fn refresh(l: L) -> c_int {
    let s = S(l);
    let group = s.field(STATE, c"Group");
    let package = s.field(STATE, c"Package");
    if s.kind(group) == T_NIL || s.kind(s.field(group, c"Parent")) == T_NIL {
        return unsafe { release(l) };
    }
    s.truncate(package);
    unsafe { (api().pushnil)(l) };
    s.set(STATE, c"Dirty");
    populate(s, group, package);
    0
}

unsafe extern "C-unwind" fn changed(l: L) -> c_int {
    let s = S(l);
    if s.kind(s.field(STATE, c"Dirty")) == T_NIL && s.kind(s.field(STATE, c"Group")) != T_NIL {
        unsafe { (api().pushboolean)(l, 1) };
        s.set(STATE, c"Dirty");
        s.call_global(c"task", c"delay", 0, |s| {
            s.num(1.);
            callback(s, STATE, refresh);
            2
        });
    }
    0
}

unsafe extern "C-unwind" fn added(l: L) -> c_int {
    let s = S(l);
    if s.kind(s.field(STATE, c"Group")) == T_NIL {
        return 0;
    }
    watch(s, STATE, 1, c"Changed", c"Changed");
    unsafe { changed(l) }
}

pub(super) fn create(s: S, group: c_int) {
    let storage = s.service(c"ServerStorage");
    remove_named(s, storage, "PackageExport");
    let package = named(s, "Model", "PackageExport");
    parent(s, package, storage);
    unsafe { (api().createtable)(s.0, 0, 6) };
    let state = s.top();
    s.dup(group);
    s.set(state, c"Group");
    s.dup(package);
    s.set(state, c"Package");
    callback(s, state, refresh);
    unsafe { (api().call)(s.0, 0, 0) };
    for (key, f) in [
        (c"Changed", changed as CFn),
        (c"Destroying", release),
        (c"ChildAdded", added),
    ] {
        callback(s, state, f);
        s.set(state, key);
    }
    for owner in [group, package] {
        watch(s, state, owner, c"Destroying", c"Destroying");
    }
    watch(s, state, group, c"Changed", c"Changed");
    each(s, s.method(group, c"GetDescendants", 1, |_| 0), |child| {
        watch(s, state, child, c"Changed", c"Changed");
    });
    let r6 = find(s, group, "R6");
    if s.kind(r6) != T_NIL {
        watch(s, state, r6, c"ChildAdded", c"ChildAdded");
        watch(s, state, r6, c"ChildRemoved", c"Changed");
    }
    s.truncate(group);
}
