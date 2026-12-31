//! BundleImporter. Reuse GetPrebuiltAssetsInfo's bundle details and keep only
//! the assembled model after a successful import. No global asset cache.
use super::*;

// Steps 0 and 1 address the two templates below.
const BODY: usize = 2;
const HEAD: usize = 3;
const ASSET: usize = 4;
const ACCESSORY: usize = 5;

const HEADS: [(&CStr, &str); 2] = [
    (
        c"meshHead",
        "rbxasset://models/LayeredClothingEditor/MeshPartHeadTemplate.rbxm",
    ),
    (
        c"partHead",
        "rbxasset://models/LayeredClothingEditor/PartHeadTemplate.rbxm",
    ),
];

pub(super) fn register(s: S, state: c_int, id: u64, items: c_int) {
    if s.kind(items) != T_TABLE {
        return;
    }
    s.int(id as i64);
    unsafe { (api().createtable)(s.0, 0, 0) };
    let job = s.top();
    s.int(id as i64);
    s.set(job, c"id");
    unsafe { (api().createtable)(s.0, 0, 0) };
    let assets = s.top();
    each(s, s.dup(items), |item| {
        if bytes(s, s.field(item, c"Type")) == b"Asset" {
            s.field(item, c"Name");
            if s.kind(s.field(item, c"Id")) != T_NIL {
                unsafe { (api().rawset)(s.0, assets) };
            }
        }
    });
    s.truncate(assets);
    s.set(job, c"assets");
    unsafe { (api().rawset)(s.0, state) };
}

pub(super) fn select(s: S, id: u64) {
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) != T_TABLE {
        return;
    }
    s.int(id as i64);
    s.set(state, c"avatar");
    let entry = preview::asset(s, state, id);
    if s.kind(entry) == T_TABLE {
        load(s, state, entry);
    } else if s.kind(entry) != T_NIL {
        s.set(state, c"body");
        snapshot::refresh(s, state);
    }
}

pub(super) fn load(s: S, state: c_int, job: c_int) {
    if s.kind(s.field(job, c"step")) == T_NIL {
        advance(s, state, job);
    }
}

fn request(s: S, state: c_int, job: c_int, step: usize) {
    s.truncate(state.max(job));
    s.int(step as i64);
    s.set(job, c"step");
    let request = s.number(s.field(state, c"request")) as u64;
    let service = s.service(c"InsertService");
    let mut args = [0; 2];
    let (method, count) = if step <= BODY {
        args[0] = s.str(HEADS.get(step).map_or(MANNEQUIN, |e| e.1));
        (c"LoadLocalAsset", 1)
    } else {
        args[0] = s.field(job, c"asset");
        if step == ASSET {
            (c"LoadAsset", 1)
        } else {
            args[1] = s.str(if step == HEAD {
                "avatar_meshpart_head"
            } else {
                "avatar_meshpart_accessory"
            });
            (c"LoadAssetWithFormat", 2)
        }
    };
    service_call(s, request, job, service, method, &args[..count], loaded);
}

fn advance(s: S, state: c_int, job: c_int) {
    s.truncate(state.max(job));
    for (i, (key, _)) in HEADS.iter().enumerate() {
        if s.kind(s.field(state, key)) == T_NIL {
            return request(s, state, job, i);
        }
    }
    let rig = s.field(job, c"rig");
    if s.kind(rig) == T_NIL {
        return request(s, state, job, BODY);
    }
    let assets = s.field(job, c"assets");
    s.field(job, c"last");
    if unsafe { (api().next)(s.0, assets) } != 0 {
        s.set(job, c"asset");
        let head = contains(bytes(s, -1), b"head");
        s.set(job, c"last");
        return request(s, state, job, if head { HEAD } else { ASSET });
    }
    s.truncate(rig);
    let head = find(s, rig, "Head");
    s.global(c"rawequal");
    s.dup(head);
    s.field(job, c"original");
    unsafe { (api().call)(s.0, 2, 1) };
    if unsafe { (api().toboolean)(s.0, -1) } != 0 {
        template(s, state, rig, head, true);
    }
    rebuild(s, rig);
    let id = s.number(s.field(job, c"id")) as u64;
    s.dup(rig);
    unsafe { (api().rawset)(s.0, state) };
    snapshot::thumbnail_ready(s, state, id, Some(rig));
    if id == s.number(s.field(state, c"avatar")) as u64 {
        s.dup(rig);
        s.set(state, c"body");
        snapshot::refresh(s, state);
    }
}

unsafe extern "C-unwind" fn loaded(l: L) -> c_int {
    let s = S(l);
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) != T_TABLE || s.number(s.field(state, c"request")) != s.number(1) {
        return 0;
    }
    if unsafe { (api().toboolean)(l, 3) } == 0 || s.kind(4) == T_NIL {
        // A later click can retry without reusing a partially assembled rig.
        for key in [c"step", c"rig", c"last", c"original"] {
            unsafe { (api().pushnil)(l) };
            s.set(2, key);
        }
        s.global(c"warn");
        s.str("unable to insert model because: ");
        s.dup(4);
        unsafe { (api().call)(l, 2, 0) };
        snapshot::thumbnail_ready(s, state, s.number(s.field(2, c"id")) as u64, None);
        return 0;
    }
    let step = s.number(s.field(2, c"step")) as usize;
    s.truncate(state);
    let has = |item, class: &str| {
        s.kind(s.method(item, c"FindFirstChildWhichIsA", 1, |s| {
            s.str(class);
            1
        })) != T_NIL
    };
    match step {
        0 | 1 => {
            s.dup(4);
            s.set(state, HEADS[step].0);
        }
        BODY => {
            s.dup(4);
            s.set(2, c"rig");
            find(s, 4, "Head");
            s.set(2, c"original");
        }
        ASSET => {
            if has(4, "Accessory") {
                request(s, state, 2, ACCESSORY);
                return 0;
            }
            let rig = s.field(2, c"rig");
            each(s, s.method(4, c"GetChildren", 1, |_| 0), |part| {
                apply(s, state, rig, part)
            });
        }
        _ => {
            unsafe { (api().rawgeti)(l, 4, 1) };
            let part = s.top();
            if is_a(s, part, "MeshPart") || (is_a(s, part, "Accessory") && has(part, "MeshPart")) {
                apply(s, state, s.field(2, c"rig"), part);
            } else if step == HEAD {
                request(s, state, 2, ASSET);
                return 0;
            }
        }
    }
    advance(s, state, 2);
    0
}

fn rebuild(s: S, rig: c_int) {
    s.method(
        s.field(rig, c"Humanoid"),
        c"BuildRigFromAttachments",
        0,
        |_| 0,
    );
    s.pop(1);
}

fn template(s: S, state: c_int, rig: c_int, old: c_int, mesh: bool) -> c_int {
    let head = s.method(
        s.field(state, if mesh { c"meshHead" } else { c"partHead" }),
        c"Clone",
        1,
        |_| 0,
    );
    s.str("Head");
    s.set(head, c"Name");
    if !mesh {
        s.field(old, c"Color");
        s.set(head, c"Color");
    }
    each(s, s.method(old, c"GetChildren", 1, |_| 0), |item| {
        if is_a(s, item, "Decal") {
            parent(s, item, head);
        }
    });
    s.truncate(head);
    s.method(old, c"Destroy", 0, |_| 0);
    parent(s, head, rig);
    rebuild(s, rig);
    head
}

fn apply(s: S, state: c_int, rig: c_int, item: c_int) {
    let replace = |part| {
        let old = find(s, rig, &name(s, part));
        if s.kind(old) != T_NIL {
            s.method(old, c"Destroy", 0, |_| 0);
        }
        parent(s, part, rig);
        rebuild(s, rig);
    };
    let face = |part| matches!(name(s, part).as_str(), "face" | "Face");
    if is_a(s, item, "Folder") && name(s, item) == "R15ArtistIntent" {
        each(s, s.method(item, c"GetChildren", 1, |_| 0), replace);
    } else if ["Accessory", "CharacterAppearance", "Tool"]
        .iter()
        .any(|kind| is_a(s, item, kind))
    {
        parent(s, item, rig);
    } else if is_a(s, item, "MeshPart") && name(s, item) == "Head" {
        replace(item);
    } else {
        let mesh = is_a(s, item, "SpecialMesh");
        if !mesh && !(is_a(s, item, "Decal") && face(item)) {
            return;
        }
        let mut head = find(s, rig, "Head");
        if s.kind(head) == T_NIL {
            return;
        }
        if mesh && is_a(s, head, "MeshPart") {
            head = template(s, state, rig, head, false);
        }
        each(s, s.method(head, c"GetChildren", 1, |_| 0), |old| {
            let obsolete = if mesh {
                is_a(s, old, "SpecialMesh")
            } else {
                face(old)
            };
            if obsolete {
                s.method(old, c"Destroy", 0, |_| 0);
            }
        });
        parent(s, item, head);
    }
}
