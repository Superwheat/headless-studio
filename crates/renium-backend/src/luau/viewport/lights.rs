//! LightGuides. Keep the selected cylinders in the engine scene so depth,
//! projection and part motion come from the same camera as the place.
use super::*;
use avatar::{each, new_instance, parent};

mod geometry;

const SETTINGS_LINK: &CStr = c"renium.lights.setting";
const SELECTION_LINK: &CStr = c"renium.lights.selection";
const ROOT: &CStr = c"renium.lights.folder";
const ROWS: &CStr = c"renium.lights.rows";
const DETACHED: &CStr = c"renium.lights.detached";
const ROW: c_int = GLOBALS - 1;

fn clear(s: S, owner: c_int, key: &CStr) {
    unsafe { (api().pushnil)(s.0) };
    s.set(owner, key);
}

fn redraw(s: S) {
    if tracked(s.0) {
        send(0, renium_ipc::Message::SceneChanged);
    }
}

fn signal(s: S, item: c_int, property: &str) -> c_int {
    s.method(item, c"GetPropertyChangedSignal", 1, |s| {
        s.str(property);
        1
    })
}

pub(super) fn install(s: S) {
    if s.kind(s.field(REGISTRY, SETTINGS_LINK)) != T_NIL {
        return;
    }
    let studio = s.field(settings(s, c"settings"), c"Studio");
    connect_signal(s, signal(s, studio, "Show Light Guides"), toggle);
    s.set(REGISTRY, SETTINGS_LINK);
    configure(s, studio);
}

unsafe extern "C-unwind" fn toggle(l: L) -> c_int {
    let s = S(l);
    configure(s, s.field(settings(s, c"settings"), c"Studio"));
    0
}

fn configure(s: S, studio: c_int) {
    if flag(s, studio, c"Show Light Guides") {
        let detached = emulation::flag(s.0, c"GetEngineFeature", "DetachedAttachments");
        unsafe { (api().pushboolean)(s.0, detached.into()) };
        s.set(REGISTRY, DETACHED);
        let selection = s.service(c"Selection");
        connect(
            s,
            selection,
            c"SelectionChangedThisFrame",
            selection_changed,
        );
        s.set(REGISTRY, SELECTION_LINK);
        unsafe { (api().createtable)(s.0, 0, 0) };
        s.set(REGISTRY, ROWS);
        s.truncate(0);
        reconcile(s);
    } else {
        let link = s.field(REGISTRY, SELECTION_LINK);
        if s.kind(link) != T_NIL {
            s.method(link, c"Disconnect", 0, |_| 0);
            clear(s, REGISTRY, SELECTION_LINK);
            s.truncate(0);
            if prune(s, s.field(REGISTRY, ROWS)) {
                redraw(s);
            }
            clear(s, REGISTRY, ROWS);
        }
    }
}

unsafe extern "C-unwind" fn selection_changed(l: L) -> c_int {
    reconcile(S(l));
    0
}

// MainPlugin.renderSelection protects Name access before examining the class.
unsafe extern "C-unwind" fn selected(l: L) -> c_int {
    let s = S(l);
    s.field(1, c"Name");
    s.field(1, c"ClassName");
    1
}

fn reconcile(s: S) {
    let rows = s.field(REGISTRY, ROWS);
    if s.kind(rows) == T_NIL {
        return;
    }
    let pcall = s.global(c"pcall");
    unsafe { (api().pushcclosurek)(s.0, selected, c"light".as_ptr(), 0, std::ptr::null()) };
    let check = s.top();
    let items = s.method(s.service(c"Selection"), c"Get", 1, |_| 0);
    let mut added = false;
    each(s, items, |light| {
        s.dup(pcall);
        s.dup(check);
        s.dup(light);
        unsafe { (api().call)(s.0, 2, 2) };
        if unsafe { (api().toboolean)(s.0, -2) == 0 }
            || !matches!(bytes(s, -1), b"PointLight" | b"SpotLight" | b"SurfaceLight")
        {
            return;
        }
        s.truncate(light);
        s.dup(light);
        unsafe { (api().rawget)(s.0, rows) };
        if s.kind(-1) == T_NIL {
            s.pop(1);
            unsafe { (api().createtable)(s.0, 0, 8) };
            let row = s.top();
            added = true;
            s.dup(light);
            s.dup(row);
            unsafe { (api().rawset)(s.0, rows) };
            s.dup(light);
            s.set(row, c"light");
            let mut root = s.field(REGISTRY, ROOT);
            if s.kind(root) == T_NIL {
                root = audio::root_folder(s, "LightGuides");
                s.dup(root);
                s.set(REGISTRY, ROOT);
            }
            let folder = new_instance(s, "Folder");
            s.field(light, c"Name");
            s.set(folder, c"Name");
            parent(s, folder, root);
            s.set(row, c"folder");
            callback(s, row, rebind);
            s.dup(row);
            unsafe { (api().call)(s.0, 1, 0) };
            s.truncate(row);
        }
        let row = s.top();
        unsafe { (api().pushboolean)(s.0, 1) };
        s.set(row, c"keep");
    });
    s.truncate(rows);
    if prune(s, rows) || added {
        redraw(s);
    }
}

fn prune(s: S, rows: c_int) -> bool {
    let mut removed = false;
    let mut keep = false;
    unsafe { (api().pushnil)(s.0) };
    let key = s.top();
    while unsafe { (api().next)(s.0, rows) } != 0 {
        let row = s.top();
        if flag(s, row, c"keep") {
            keep = true;
            clear(s, row, c"keep");
        } else {
            removed = true;
            disconnect(s, row);
            clear(s, row, c"light");
            clear(s, row, c"handles");
            s.method(s.field(row, c"folder"), c"Destroy", 0, |_| 0);
            s.dup(key);
            unsafe {
                (api().pushnil)(s.0);
                (api().rawset)(s.0, rows)
            };
        }
        s.truncate(key);
    }
    if removed && !keep {
        audio::remove_empty_root(s, s.field(REGISTRY, ROOT));
        clear(s, REGISTRY, ROOT);
    }
    removed
}

fn callback(s: S, row: c_int, handler: CFn) {
    s.dup(row);
    unsafe { (api().pushcclosurek)(s.0, handler, c"light".as_ptr(), 1, std::ptr::null()) };
}

fn disconnect(s: S, row: c_int) {
    let links = s.field(row, c"links");
    if s.kind(links) != T_NIL {
        each(s, links, |conn| {
            s.method(conn, c"Disconnect", 0, |_| 0);
        });
    }
    s.pop(1);
}

fn watch(s: S, links: c_int, sig: c_int, handler: CFn) {
    s.int(i64::from(unsafe { (api().objlen)(s.0, links) }) + 1);
    s.method(sig, c"Connect", 1, |s| {
        callback(s, ROW, handler);
        1
    });
    unsafe { (api().rawset)(s.0, links) };
    s.pop(1);
}

unsafe extern "C-unwind" fn rebind(l: L) -> c_int {
    let s = S(l);
    let initial = s.top() > 0;
    paint(s, true);
    if !initial {
        redraw(s);
    }
    0
}

unsafe extern "C-unwind" fn changed(l: L) -> c_int {
    let s = S(l);
    let field = if s.top() == 0 { &[][..] } else { bytes(s, 1) };
    match field {
        b"Color" | b"Enabled" => {
            let (src, dst) = if field == b"Color" {
                (c"Color", c"Color3")
            } else {
                (c"Enabled", c"Visible")
            };
            let handles = s.field(ROW, c"handles");
            if s.kind(handles) == T_NIL {
                return 0;
            }
            let value = s.field(s.field(ROW, c"light"), src);
            each(s, s.dup(handles), |handle| {
                s.dup(value);
                s.set(handle, dst);
            });
        }
        b"Parent" => paint(s, true),
        b"" | b"Range" | b"Angle" | b"Face" => paint(s, false),
        _ => return 0,
    }
    redraw(s);
    0
}

fn paint(s: S, bind: bool) {
    s.truncate(0);
    let light = s.field(ROW, c"light");
    if s.kind(light) == T_NIL {
        return;
    }
    let kind = s.field(light, c"ClassName");
    let class = bytes(s, kind);
    if bind {
        disconnect(s, ROW);
        unsafe { (api().createtable)(s.0, 1, 0) };
        watch(s, s.top(), s.field(light, c"Changed"), changed);
        s.set(ROW, c"links");
    }
    let links = s.field(ROW, c"links");
    let mut item = s.field(light, c"Parent");
    let mut size = [0.; 3];
    if class == b"SurfaceLight" && is(s, item, "BasePart") {
        if bind {
            watch(s, links, signal(s, item, "Size"), changed);
        }
        size = read_vec3(s, s.field(item, c"Size"), [c"X", c"Y", c"Z"]);
        s.truncate(item);
    }
    let detached = flag(s, REGISTRY, DETACHED);
    let attachment = is(s, item, "Attachment");
    clear(s, ROW, c"offset");
    if attachment {
        // _setAncestry multiplies local attachment frames up to the nearest
        // PVInstance. With DetachedAttachments, skip folders and use Terrain
        // for an attachment chain without a physical ancestor.
        while s.kind(item) != T_NIL && !is(s, item, "PVInstance") {
            if is(s, item, "Attachment") {
                if bind {
                    watch(s, links, signal(s, item, "CFrame"), changed);
                    watch(s, links, signal(s, item, "Parent"), rebind);
                }
                let cf = s.field(item, c"CFrame");
                let previous = s.field(ROW, c"offset");
                if s.kind(previous) != T_NIL {
                    s.method(cf, c"ToWorldSpace", 1, |s| {
                        s.dup(previous);
                        1
                    });
                } else {
                    s.pop(1);
                }
                s.set(ROW, c"offset");
            } else if !detached {
                break;
            }
            s.field(item, c"Parent");
            s.set(ROW, c"next");
            s.truncate(links);
            item = s.field(ROW, c"next");
        }
        clear(s, ROW, c"next");
        if detached && s.kind(item) == T_NIL {
            item = s.field(s.global(c"workspace"), c"Terrain");
        }
    }
    if !is(s, item, if detached { "PVInstance" } else { "BasePart" }) {
        let folder = s.field(ROW, c"folder");
        s.method(folder, c"ClearAllChildren", 0, |_| 0);
        clear(s, ROW, c"handles");
        clear(s, ROW, c"adornee");
        return;
    }
    s.dup(item);
    s.set(ROW, c"adornee");
    s.truncate(kind);
    let range = s.number(s.field(light, c"Range"));
    let (angle, face) = if class == b"PointLight" {
        (0., 2)
    } else {
        (
            s.number(s.field(light, c"Angle")),
            s.number(s.field(s.field(light, c"Face"), c"Value")) as u8,
        )
    };
    let new = s.kind(s.field(ROW, c"handles")) == T_NIL;
    if new {
        unsafe { (api().createtable)(s.0, 0, 0) };
        s.set(ROW, c"handles");
    }
    let mut index = 0;
    geometry::wireframe(class, range, angle, face, size, |cylinder| {
        index += 1;
        s.truncate(kind);
        let handles = s.field(ROW, c"handles");
        if new {
            let item = new_instance(s, "CylinderHandleAdornment");
            s.num(0.5);
            s.set(item, c"Transparency");
            s.field(light, c"Color");
            s.set(item, c"Color3");
            s.field(light, c"Enabled");
            s.set(item, c"Visible");
            s.int(i64::from(index));
            s.dup(item);
            unsafe { (api().rawset)(s.0, handles) };
            s.truncate(item);
        } else {
            unsafe { (api().rawgeti)(s.0, handles, index) };
        }
        let handle = s.top();
        let cf = push_with(s, 0, &Value::CFrame(cylinder.frame));
        if attachment {
            let offset = s.field(ROW, c"offset");
            s.method(offset, c"ToWorldSpace", 1, |s| {
                s.dup(cf);
                1
            });
        }
        s.set(handle, c"CFrame");
        s.num(cylinder.height);
        s.set(handle, c"Height");
        s.num(cylinder.radius);
        s.set(handle, c"Radius");
        if let Some(inner) = cylinder.inner {
            s.num(inner);
            s.set(handle, c"InnerRadius");
        }
        if new || bind {
            s.field(ROW, c"adornee");
            s.set(handle, c"Adornee");
        }
        if new {
            parent(s, handle, s.field(ROW, c"folder"));
        }
    });
}
