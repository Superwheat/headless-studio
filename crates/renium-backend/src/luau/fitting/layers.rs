//! PreviewClothing and LayerOrderManager. Zero denotes the edited WrapLayer;
//! all other IDs address a catalog model or a confirmed Explorer clone.
use super::*;

pub(super) fn select(s: S, ids: &[u64]) {
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) != T_TABLE {
        return;
    }
    let request = s.number(s.field(state, c"request")) as u64;
    unsafe { (api().createtable)(s.0, ids.len() as c_int, 0) };
    let list = s.top();
    s.dup(list);
    s.set(state, c"layers");
    let mut ready = true;
    for (index, &id) in ids.iter().enumerate() {
        s.truncate(list);
        s.int(index as i64 + 1);
        s.int(id as i64);
        unsafe { (api().rawset)(s.0, list) };
        if id == 0 {
            s.int(index as i64 + 1);
            s.set(state, c"editOrder");
            continue;
        }
        let kind = s.kind(preview::asset(s, state, id));
        ready &= kind == T_USERDATA;
        if kind == T_NIL && preview::TABS[1].contains(&id) {
            // Reserve the slot before yielding so reordering never downloads twice.
            let key = s.int(id as i64);
            s.dup(key);
            unsafe {
                (api().pushboolean)(s.0, 0);
                (api().rawset)(s.0, state);
            }
            service_call(
                s,
                request,
                key,
                s.service(c"InsertService"),
                c"LoadAsset",
                &[key],
                loaded,
            );
        }
    }
    if ready {
        snapshot::refresh(s, state);
    }
}

unsafe extern "C-unwind" fn loaded(l: L) -> c_int {
    let s = S(l);
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) != T_TABLE || s.number(s.field(state, c"request")) != s.number(1) {
        return 0;
    }
    let id = s.number(2) as u64;
    if unsafe { (api().toboolean)(l, 3) } != 0 && s.kind(4) == T_USERDATA {
        let items = s.method(4, c"GetChildren", 1, |_| 0);
        s.dup(2);
        unsafe { (api().rawgeti)(l, items, 1) };
    } else {
        s.dup(2);
        unsafe { (api().pushnil)(l) };
    }
    unsafe { (api().rawset)(l, state) };
    let mut active = false;
    each(s, s.field(state, c"layers"), |item| {
        active |= s.number(item) as u64 == id
    });
    if active {
        snapshot::refresh(s, state);
    }
    0
}

fn weld(s: S, mesh: c_int, body: c_int, target: c_int) {
    let joint = new_instance(s, "Weld");
    s.dup(mesh);
    s.set(joint, c"Part0");
    let part = if is_a(s, target, "Attachment") {
        s.field(target, c"Parent")
    } else {
        find(s, body, "HumanoidRootPart")
    };
    if s.kind(part) == T_NIL {
        return;
    }
    s.dup(part);
    s.set(joint, c"Part1");
    s.method(s.field(mesh, c"CFrame"), c"ToObjectSpace", 1, |s| {
        s.field(part, c"CFrame");
        1
    });
    s.set(joint, c"C0");
    parent(s, joint, mesh);
    unsafe { (api().pushboolean)(s.0, 0) };
    s.set(mesh, c"Anchored");
}

pub(super) fn dress(s: S, state: c_int, body: c_int, handle: c_int, target: c_int) {
    let wrap = by_class(s, handle, "WrapLayer");
    if s.kind(wrap) != T_NIL {
        let order = s.number(s.field(state, c"editOrder")).max(1.);
        s.num(order);
        s.set(wrap, c"Order");
    }
    s.truncate(target);
    weld(s, handle, body, target);
    s.truncate(body);
    let list = s.field(state, c"layers");
    if s.kind(list) != T_TABLE {
        return;
    }
    let mut order = 0;
    each(s, list, |entry| {
        order += 1;
        let id = s.number(entry) as u64;
        if id == 0 {
            return;
        }
        let asset = preview::asset(s, state, id);
        if s.kind(asset) != T_USERDATA {
            return;
        }
        let item = s.method(asset, c"Clone", 1, |_| 0);
        let wrap = s.method(item, c"FindFirstChildWhichIsA", 1, |s| {
            s.str("WrapLayer");
            unsafe { (api().pushboolean)(s.0, 1) };
            2
        });
        if s.kind(wrap) == T_NIL {
            return;
        }
        s.int(order);
        s.set(wrap, c"Order");
        let mesh = s.field(wrap, c"Parent");
        if is_a(s, item, "Accessory") {
            unsafe { (api().pushboolean)(s.0, 0) };
            s.set(mesh, c"Anchored");
        } else {
            let mount = by_class(s, mesh, "Attachment");
            let key = if s.kind(mount) != T_NIL {
                name(s, mount)
            } else {
                "BodyFrontAttachment".into()
            };
            s.truncate(mesh);
            let target = s.method(body, c"FindFirstChild", 1, |s| {
                s.str(&key);
                unsafe { (api().pushboolean)(s.0, 1) };
                2
            });
            if is_a(s, target, "Attachment") {
                cage::align(s, mesh, target, body, false);
                s.truncate(target);
            }
            weld(s, mesh, body, target);
        }
        parent(s, item, body);
    });
}
