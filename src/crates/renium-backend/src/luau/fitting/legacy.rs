//! FinishEditing.convertToLegacy. CreateMeshPartAsync supplies the intrinsic
//! mesh size, which differs from both the source and user-edited part sizes.
use super::*;

pub(super) fn begin(s: S, request: u64) -> bool {
    let state = s.field(REGISTRY, STATE);
    let source = s.field(state, c"source");
    if !is_a(s, source, "MeshPart") {
        s.truncate(0);
        return false;
    }
    let id = s.text(s.field(source, c"MeshId")).unwrap();
    s.int(request as i64);
    s.set(state, c"conversion");
    create_mesh(s, request, "", &id, c"Default", loaded);
    true
}

unsafe extern "C-unwind" fn loaded(l: L) -> c_int {
    let s = S(l);
    let request = s.number(1) as u64;
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) != T_TABLE || s.number(s.field(state, c"conversion")) as u64 != request {
        return 0;
    }
    if unsafe { (api().toboolean)(l, 3) } == 0 {
        send(
            request,
            Message::AccessoryFitState(Update::Error(s.text(4).unwrap_or_default())),
        );
    } else {
        let size = if s.kind(4) == T_NIL {
            vector(s, s.field(state, c"source"), c"Size")
        } else {
            let size = vector(s, 4, c"Size");
            s.method(4, c"Destroy", 0, |_| 0);
            size
        };
        s.truncate(0);
        generate(s, request, Some(size));
    }
    0
}

fn scale(s: S, mesh: c_int, factor: [f32; 3], size: [f32; 3], original: [f32; 3]) {
    let value = std::array::from_fn(|i| factor[i] * (size[i] / original[i]));
    push_with(s, 0, &Value::Vector3(value));
    s.set(mesh, c"Scale");
}

pub(super) fn resize(s: S, source: c_int, handle: c_int) {
    let mesh = by_class(s, handle, "SpecialMesh");
    if s.kind(mesh) != T_NIL {
        scale(
            s,
            mesh,
            vector(s, mesh, c"Scale"),
            vector(s, handle, c"Size"),
            vector(s, source, c"Size"),
        );
    }
    s.truncate(handle);
}

pub(super) fn convert(s: S, handle: c_int, mesh_size: [f32; 3]) -> c_int {
    let part = named(s, "Part", "Handle");
    for key in [c"Size", c"CFrame"] {
        s.field(handle, key);
        s.set(part, key);
    }
    let mut texture = s.text(s.field(handle, c"TextureID")).unwrap();
    each(s, s.method(handle, c"GetChildren", 1, |_| 0), |child| {
        if is_a(s, child, "SurfaceAppearance") {
            texture = s.text(s.field(child, c"ColorMap")).unwrap();
        } else if !is_a(s, child, "TouchTransmitter")
            && !(is_a(s, child, "Vector3Value")
                && s.text(s.field(child, c"Name")).as_deref() == Some("OriginalSize"))
        {
            parent(s, s.method(child, c"Clone", 1, |_| 0), part);
        }
    });
    s.truncate(part);
    let mesh = new_instance(s, "SpecialMesh");
    s.field(handle, c"MeshId");
    s.set(mesh, c"MeshId");
    s.str(&texture);
    s.set(mesh, c"TextureId");
    scale(s, mesh, [1.; 3], vector(s, part, c"Size"), mesh_size);
    parent(s, mesh, part);
    s.truncate(part);
    let config = s.method(part, c"FindFirstChild", 1, |s| {
        s.str("ThumbnailConfiguration");
        unsafe { (api().pushboolean)(s.0, 1) };
        2
    });
    if is_a(s, config, "Configuration") {
        let target = find(s, config, "ThumbnailCameraTarget");
        if is_a(s, target, "ObjectValue") {
            s.dup(part);
            s.set(target, c"Value");
        }
    }
    s.method(handle, c"Destroy", 0, |_| 0);
    s.truncate(part);
    part
}
