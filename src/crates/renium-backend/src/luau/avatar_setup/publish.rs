//! SubmitDialog and useAvailableSubmitChoices. Only the Studio dialog may publish.
use super::*;
use renium_ipc::{AVATAR_R15_PARTS, AvatarAsset};

pub(super) fn filter(s: S, root: c_int, body: bool) {
    let rigs = emulation::flag(s.0, c"GetFastFlag", "AvatarPreviewerFilterRigDescriptions");
    each(s, s.method(root, c"GetDescendants", 1, |_| 0), |node| {
        let keep = if is_a(s, node, "BasePart") {
            let part = name(s, node);
            if body {
                part == "HumanoidRootPart" || AVATAR_R15_PARTS.contains(&part.as_str())
            } else {
                part == "Handle"
            }
        } else {
            [
                "Animation",
                "Attachment",
                "BaseWrap",
                "DataModelMesh",
                "FaceControls",
                "Humanoid",
                "SurfaceAppearance",
                "WrapTextureTransfer",
                "BodyColors",
            ]
            .iter()
            .any(|k| is_a(s, node, k))
                || (body && is_a(s, node, "ValueBase"))
                || (is_a(s, node, "LocalScript") && name(s, node) == "Animate")
                || (rigs
                    && [
                        "HumanoidRigDescription",
                        "DigitsRigDescription",
                        "AnimationConstraint",
                        "JointInstance",
                    ]
                    .iter()
                    .any(|k| is_a(s, node, k)))
        };
        if !keep {
            s.method(node, c"Destroy", 0, |_| 0);
        }
    });
}

pub(super) fn accessory(s: S, objs: c_int, id: u64, label: &str, shoe: bool) -> c_int {
    let part = instance_with(s, objs, id);
    let owner = s.field(part, c"Parent");
    let item = if is_a(s, owner, "Accessory") {
        s.method(owner, c"Clone", 1, |_| 0)
    } else if is_a(s, part, "BasePart") {
        let acc = new_instance(s, "Accessory");
        let handle = s.method(part, c"Clone", 1, |_| 0);
        s.str("Handle");
        s.set(handle, c"Name");
        parent(s, handle, acc);
        acc
    } else {
        s.method(part, c"Clone", 1, |_| 0)
    };
    s.str(label);
    s.set(item, c"Name");
    let attrs = s.method(item, c"GetAttributes", 1, |_| 0);
    unsafe { (api().pushnil)(s.0) };
    while unsafe { (api().next)(s.0, attrs) } != 0 {
        s.pop(1);
        s.method(item, c"SetAttribute", 0, |s| {
            s.dup(attrs + 1);
            unsafe { (api().pushnil)(s.0) };
            2
        });
    }
    if shoe {
        each(s, s.method(item, c"GetDescendants", 1, |_| 0), |node| {
            if is_a(s, node, "ValueBase")
                || (is_a(s, node, "Weld") && name(s, node) == "AccessoryWeld")
            {
                s.method(node, c"Destroy", 0, |_| 0);
            }
        });
    } else {
        filter(s, item, false);
    }
    s.truncate(item);
    item
}

pub(in crate::luau) fn open(l: L, request: u64, items: &[AvatarAsset], batch: bool) {
    if items.is_empty() {
        return;
    }
    if let Err(e) = run(l, |t| {
        let s = S(t);
        if crate::fs::isolate_dir().is_some() {
            raise(s, "Save to Roblox is unavailable in isolated sessions");
        }
        let objs = s.field(REGISTRY, c"renium.objs");
        let types = s.field(s.global(c"Enum"), c"AssetType");
        let queue = table(s);
        for (i, item) in items.iter().enumerate() {
            s.int(i as i64 + 1);
            let row = table(s);
            let list = table(s);
            let model = if item.kind == "Body" {
                let body = s.method(instance_with(s, objs, item.instance), c"Clone", 1, |_| 0);
                filter(s, body, true);
                body
            } else if let Some(right) = item.right {
                let pair = named(s, "Model", &item.name);
                for (id, label) in [
                    (item.instance, "LeftShoeAccessory"),
                    (right, "RightShoeAccessory"),
                ] {
                    parent(s, accessory(s, objs, id, label, true), pair);
                    s.truncate(pair);
                }
                pair
            } else {
                accessory(s, objs, item.instance, &item.name, false)
            };
            s.int(1);
            s.dup(model);
            unsafe { (api().rawset)(t, list) };
            s.truncate(list);
            s.set(row, c"instances");
            if matches!(item.kind.as_str(), "Body" | "Shoes") {
                s.str(&item.kind);
            } else {
                with_cstr(&item.kind, |key| s.field(types, key));
            }
            s.set(row, c"kind");
            unsafe { (api().rawset)(t, queue) };
        }
        next(s, request, queue, 1, batch);
    }) {
        fail(request, &e);
    }
}

fn next(s: S, request: u64, queue: c_int, i: c_int, batch: bool) {
    let total = unsafe { (api().objlen)(s.0, queue) };
    if i > total {
        return;
    }
    let service = s.service(c"StudioAssetService");
    unsafe { (api().rawgeti)(s.0, queue, i) };
    let row = s.top();
    if batch {
        s.int(i.into());
        s.set(queue, c"index");
        s.method(s.service(c"MemStorageService"), c"SetItem", 0, |s| {
            s.str("Toolbox.SaveToRobloxProgress");
            s.str(&format!("{i},{total}"));
            2
        });
    }
    s.method(service, c"ShowSaveToRoblox", 0, |s| {
        s.field(row, c"instances");
        s.field(row, c"kind");
        if !batch {
            return 2;
        }
        push_with(s, 0, &Value::Bool(i != total));
        3
    });
    if i < total {
        let done = s.field(service, c"OnUGCSubmitCompleted");
        service_call(s, request, queue, done, c"Wait", &[], completed);
    }
}

unsafe extern "C-unwind" fn completed(l: L) -> c_int {
    let s = S(l);
    let request = s.number(1) as u64;
    if unsafe { (api().toboolean)(l, 3) } == 0 {
        fail(request, &s.text(4).unwrap_or_default());
    } else if unsafe { (api().toboolean)(l, 4) } == 0 {
        next(
            s,
            request,
            2,
            s.number(s.field(2, c"index")) as c_int + 1,
            true,
        );
    }
    0
}
