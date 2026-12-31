//! AccessoryUtil.attachClothingItem and FinishEditing.generateCagedAccessory.
use super::*;

fn clear_welds(s: S, handle: c_int) {
    let base = s.top();
    each(s, s.method(handle, c"GetDescendants", 1, |_| 0), |joint| {
        if ["WeldConstraint", "Weld", "Motor6D"]
            .iter()
            .any(|kind| is_a(s, joint, kind))
        {
            s.method(joint, c"Destroy", 0, |_| 0);
        }
    });
    s.truncate(base);
}

pub(super) fn mannequin(s: S, state: c_int, torso: c_int) -> c_int {
    let model = named(s, "Model", "Mannequin");
    s.str("Torso");
    s.set(torso, c"Name");
    parent(s, torso, model);
    s.dup(torso);
    s.set(model, c"PrimaryPart");
    let wrap = new_instance(s, "WrapTarget");
    let layer = by_class(s, s.field(state, c"source"), "WrapLayer");
    s.field(layer, c"ReferenceMeshId");
    s.set(wrap, c"CageMeshId");
    parent(s, wrap, torso);
    parent(s, new_instance(s, "Humanoid"), model);
    parent(s, named(s, "Attachment", "BodyFrontAttachment"), torso);
    s.truncate(model);
    model
}

pub(super) fn align(s: S, handle: c_int, target: c_int, model: c_int, custom: bool) -> bool {
    let layer = by_class(s, handle, "WrapLayer");
    if s.kind(layer) == T_NIL {
        s.pop(1);
        return false;
    }
    clear_welds(s, handle);
    if custom {
        // attachClothingItem PCs 154-170: torso * inverse(CageOrigin) - cage offset.
        let offset = s.method(layer, c"GetCageOffset", 1, |_| 0);
        let delta = read_vec3(s, offset, [c"X", c"Y", c"Z"]).map(|v| -v);
        s.truncate(layer);
        let cf = s.field(s.field(target, c"Parent"), c"CFrame");
        let inverse = s.method(s.field(layer, c"CageOrigin"), c"Inverse", 1, |_| 0);
        let rotated = s.method(cf, c"ToWorldSpace", 1, |s| {
            s.dup(inverse);
            1
        });
        s.method(translation(s, delta), c"ToWorldSpace", 1, |s| {
            s.dup(rotated);
            1
        });
        s.set(handle, c"CFrame");
        return true;
    }
    let mut body = by_class(s, s.field(target, c"Parent"), "WrapTarget");
    if s.kind(body) == T_NIL {
        body = s.method(model, c"FindFirstChildWhichIsA", 1, |s| {
            s.str("WrapTarget");
            unsafe { (api().pushboolean)(s.0, 1) };
            2
        });
        if s.kind(body) == T_NIL {
            return false;
        }
    }
    let origin = s.field(body, c"ImportOriginWorld");
    let relative = s.method(
        s.field(layer, c"ImportOriginWorld"),
        c"ToObjectSpace",
        1,
        |s| {
            s.field(handle, c"CFrame");
            1
        },
    );
    s.method(origin, c"ToWorldSpace", 1, |s| {
        s.dup(relative);
        1
    });
    s.set(handle, c"CFrame");
    true
}

pub(super) fn publish(
    s: S,
    state: c_int,
    request: u64,
    edited: c_int,
    handle: c_int,
    name: &str,
) -> bool {
    let layer = by_class(s, handle, "WrapLayer");
    if s.kind(layer) == T_NIL {
        s.pop(1);
        return false;
    }
    clear_welds(s, handle);
    let temp = named(s, "Model", name);
    s.dup(temp);
    s.set(state, c"pending");
    parent(s, handle, temp);
    parent(s, temp, s.global(c"workspace"));
    s.truncate(layer);
    let preview = by_class(s, edited, "WrapLayer");
    s.field(preview, c"AutoSkin");
    s.set(layer, c"AutoSkin");
    let types = s.field(s.global(c"Enum"), c"CageType");
    for key in [c"Inner", c"Outer"] {
        let kind = s.field(types, key);
        let vertices = s.method(preview, c"GetVertices", 1, |s| {
            s.dup(kind);
            1
        });
        s.method(layer, c"ModifyVertices", 0, |s| {
            s.dup(kind);
            s.dup(vertices);
            2
        });
        s.truncate(types);
    }
    s.dup(layer);
    s.set(state, c"layer");
    s.int(request as i64);
    s.set(state, c"publishing");
    publish_mesh(s, request, c"Inner");
    true
}

fn publish_mesh(s: S, request: u64, key: &CStr) {
    s.truncate(0);
    let layer = s.field(s.field(REGISTRY, STATE), c"layer");
    let kind = s.field(s.field(s.global(c"Enum"), c"CageType"), key);
    let service = s.service(c"PublishService");
    service_call(
        s,
        request,
        kind,
        service,
        c"PublishCageMeshAsync",
        &[layer, kind],
        published,
    );
}

unsafe extern "C-unwind" fn published(l: L) -> c_int {
    let s = S(l);
    let request = s.number(1) as u64;
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) != T_TABLE || s.number(s.field(state, c"publishing")) as u64 != request {
        return 0;
    }
    if unsafe { (api().toboolean)(l, 3) } == 0 {
        release(s);
        send(
            request,
            Message::AccessoryFitState(Update::Error(s.text(4).unwrap_or_default())),
        );
    } else if s.text(s.field(2, c"Name")).as_deref() == Some("Inner") {
        s.dup(4);
        s.set(state, c"inner");
        publish_mesh(s, request, c"Outer");
    } else {
        let layer = s.field(state, c"layer");
        s.field(state, c"inner");
        s.set(layer, c"ReferenceMeshId");
        s.dup(4);
        s.set(layer, c"CageMeshId");
        s.str("HandleWrapLayer");
        s.set(layer, c"Name");
        let handle = s.field(layer, c"Parent");
        let name = s
            .text(s.field(s.field(state, c"pending"), c"Name"))
            .unwrap();
        s.truncate(handle);
        finish(s, request, handle, name);
    }
    0
}
