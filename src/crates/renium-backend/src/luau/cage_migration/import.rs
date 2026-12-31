//! CageMeshMigrationTool Functions/processBundle, processHead and processAccessory.
//! Keep each import's snapshot and bundle cursor in its own yielding call context.
use super::*;
use renium_ipc::CageImport;

fn table(s: S) -> c_int {
    unsafe { (api().createtable)(s.0, 0, 0) };
    s.top()
}

fn cage_map(s: S, rig: c_int) {
    let map = table(s);
    each(s, s.method(rig, c"GetChildren", 1, |_| 0), |part| {
        if is_a(s, part, "MeshPart") {
            let name = s.text(s.field(part, c"Name")).unwrap();
            let info = table(s);
            s.field(part, c"Size");
            s.set(info, c"size");
            if s.kind(by_class(s, part, "WrapTarget")) == T_NIL {
                s.pop(1);
                by_class(s, part, "WrapLayer");
            }
            s.set(info, c"cageMesh");
            s.set(map, &cstr(&name));
        }
    });
    s.truncate(map);
}

fn warn(s: S, message: &str) {
    s.global(c"warn");
    s.str(message);
    unsafe { (api().call)(s.0, 1, 0) };
}

fn display(s: S, index: c_int) -> String {
    s.global(c"tostring");
    s.dup(index);
    unsafe { (api().call)(s.0, 1, 1) };
    let value = s.text(-1).unwrap();
    s.pop(1);
    value
}

fn process_asset(s: S, folder: c_int, map: c_int) {
    each(s, s.method(folder, c"GetDescendants", 1, |_| 0), |part| {
        if !is_a(s, part, "MeshPart") {
            return;
        }
        let name = s.text(s.field(part, c"Name")).unwrap();
        s.pop(1);
        let info = s.field(map, &cstr(&name));
        if s.kind(info) == T_NIL {
            return warn(s, &format!("No cage mesh found for {name}"));
        }
        each(s, s.method(part, c"GetChildren", 1, |_| 0), |child| {
            if is_a(s, child, "BaseWrap") {
                s.method(child, c"Destroy", 0, |_| 0);
            }
        });
        s.truncate(info);
        let clone = s.method(s.field(info, c"cageMesh"), c"Clone", 1, |_| 0);
        if is_a(s, clone, "WrapTarget") {
            s.num(1.);
            s.set(clone, c"Stiffness");
        }
        parent(s, clone, part);
        s.truncate(info);
        let size = s.field(part, c"Size");
        let imported = s.field(info, c"size");
        let same = s.method(size, c"FuzzyEq", 1, |s| {
            s.dup(imported);
            1
        });
        if unsafe { (api().toboolean)(s.0, same) } == 0 {
            let path = s.text(s.method(part, c"GetFullName", 1, |_| 0)).unwrap();
            warn(s, &format!("{path} bounding box mismatch:"));
            warn(s, &format!("\timported: {}", display(s, imported)));
            warn(s, &format!("\tproduction: {}", display(s, size)));
        }
    });
}

pub(super) fn start(s: S, request: u64, kind: CageImport, id: f64, rig: u64) {
    let model = instance_with(s, s.field(REGISTRY, c"renium.objs"), rig);
    if !is_a(s, model, "Model") {
        return;
    }
    let job = table(s);
    cage_map(s, model);
    s.set(job, c"map");
    match kind {
        CageImport::Bundle => service_call(
            s,
            request,
            job,
            s.service(c"AssetService"),
            c"GetBundleDetailsAsync",
            &[s.num(id)],
            bundle,
        ),
        CageImport::Head => download(s, request, job, id, "Head"),
        CageImport::Accessory => download(s, request, job, id, "Hat"),
    }
}

// service_call callbacks receive request, context, success and result.
const JOB: c_int = 2;

fn succeeded(s: S) -> bool {
    if unsafe { (api().toboolean)(s.0, 3) } != 0 {
        return true;
    }
    fail(s.number(1) as u64, &s.text(4).unwrap_or_default());
    false
}

unsafe extern "C-unwind" fn bundle(l: L) -> c_int {
    let s = S(l);
    if succeeded(s) {
        s.field(4, c"Items");
        s.set(JOB, c"items");
        next_product(s);
    }
    0
}

fn next_product(s: S) {
    s.truncate(JOB);
    let items = s.field(JOB, c"items");
    if s.kind(items) == T_NIL {
        return;
    }
    let index = s.number(s.field(JOB, c"index")) as c_int + 1;
    unsafe { (api().rawgeti)(s.0, items, index) };
    if s.kind(-1) == T_NIL {
        return;
    }
    let id = s.field(s.top(), c"Id");
    s.dup(id);
    s.set(JOB, c"id");
    s.int(index.into());
    s.set(JOB, c"index");
    let asset = s.field(s.field(s.global(c"Enum"), c"InfoType"), c"Asset");
    service_call(
        s,
        s.number(1) as u64,
        JOB,
        s.service(c"MarketplaceService"),
        c"GetProductInfo",
        &[id, asset],
        product,
    );
}

unsafe extern "C-unwind" fn product(l: L) -> c_int {
    let s = S(l);
    if succeeded(s) {
        let name = match s.number(s.field(4, c"AssetTypeId")) as i32 {
            17 => "Head",
            27 => "Torso",
            28 => "RightArm",
            29 => "LeftArm",
            30 => "LeftLeg",
            31 => "RightLeg",
            _ => {
                next_product(s);
                return 0;
            }
        };
        let id = s.number(s.field(JOB, c"id"));
        s.truncate(JOB);
        download(s, s.number(1) as u64, JOB, id, name);
    }
    0
}

fn download(s: S, request: u64, job: c_int, id: f64, name: &str) {
    let folder = named(s, "Folder", name);
    parent(s, folder, s.global(c"workspace"));
    s.method(s.service(c"CollectionService"), c"AddTag", 0, |s| {
        s.dup(folder);
        s.str(TAG);
        2
    });
    s.dup(folder);
    s.set(job, c"folder");
    s.truncate(job);
    let format = match name {
        "Head" => "rbx-format/avatar_meshpart_head",
        "Hat" => "rbx-format/avatar_meshpart_accessory",
        _ => {
            return service_call(
                s,
                request,
                job,
                s.service(c"InsertService"),
                c"LoadAsset",
                &[s.num(id)],
                downloaded,
            );
        }
    };
    s.num(id);
    s.set(job, c"id");
    let url = format!("https://assetgame.roblox.com/asset/?id={id}");
    service_call(
        s,
        request,
        job,
        s.service(c"UGCValidationService"),
        c"FetchAssetWithFormat",
        &[s.str(&url), s.str(format)],
        downloaded,
    );
}

unsafe extern "C-unwind" fn downloaded(l: L) -> c_int {
    let s = S(l);
    if !succeeded(s) {
        return 0;
    }
    let folder = s.field(JOB, c"folder");
    if s.kind(4) == T_TABLE {
        unsafe { (api().rawgeti)(l, 4, 1) };
        parent(s, s.top(), folder);
        if s.text(s.field(folder, c"Name")).as_deref() == Some("Hat") {
            s.str(&display(s, s.field(JOB, c"id")));
            s.set(folder, c"Name");
        }
    } else {
        each(s, s.method(4, c"GetChildren", 1, |_| 0), |child| {
            parent(s, child, folder)
        });
    }
    s.truncate(folder);
    process_asset(s, folder, s.field(JOB, c"map"));
    next_product(s);
    0
}
