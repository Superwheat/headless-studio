//! LuaMeshEditingModule WrapUtil and WireframeMeshView.
use super::*;
use renium_ipc::{AccessoryCage, AccessoryPoints};
use std::collections::HashSet;

// WrapUtil scales along the part axes, even for an inner ReferenceOrigin.
fn scale(s: S, handle: c_int, layer: c_int, scaled: bool) -> impl Fn([f32; 3], bool) -> [f32; 3] {
    let size = vector(s, handle, c"Size");
    let mesh = vector(s, handle, c"MeshSize");
    let origin = (scaled && size != mesh).then(|| {
        let cf = read_cframe(s, s.field(layer, c"CageOrigin"));
        s.pop(1);
        cf
    });
    move |v, inverse| {
        let Some(cf) = origin else { return v };
        let (size, mesh) = if inverse { (mesh, size) } else { (size, mesh) };
        let delta: [f32; 3] = std::array::from_fn(|i| {
            let row = &cf[3 + i * 3..];
            let x = cf[i] + row[0] * v[0] + row[1] * v[1] + row[2] * v[2];
            x * (size[i] / mesh[i]) - cf[i]
        });
        std::array::from_fn(|i| cf[3 + i] * delta[0] + cf[6 + i] * delta[1] + cf[9 + i] * delta[2])
    }
}

fn set_vertex(s: S, vertices: c_int, index: i64, v: [f32; 3]) {
    let top = s.top();
    let value = push_with(s, 0, &Value::Vector3(v));
    s.int(index);
    s.dup(value);
    unsafe { (api().rawset)(s.0, vertices) };
    s.truncate(top);
}

fn topology(s: S, state: c_int, faces: c_int) -> Vec<[u32; 2]> {
    // Faces are packed zero-based triples. Emit each shared edge just once.
    let mut seen = HashSet::with_capacity(unsafe { (api().objlen)(s.0, faces) } as usize / 2);
    let mut triangle = [0; 3];
    let mut i = 0;
    each(s, faces, |entry| {
        triangle[i] = s.number(entry) as c_int + 1;
        i = (i + 1) % 3;
        if i != 0 {
            return;
        }
        let [a, b, c] = triangle;
        for (u, v) in [(a, b), (b, c), (c, a)] {
            seen.insert((u.min(v), u.max(v)));
        }
    });
    // Keep the unique endpoint pairs in the fitting session until this cage closes.
    unsafe { (api().createtable)(s.0, 2 * seen.len() as c_int, 0) };
    let table = s.top();
    let mut edges = Vec::with_capacity(seen.len());
    for (u, v) in seen {
        for (i, index) in [u, v].into_iter().enumerate() {
            s.int((2 * edges.len() + i + 1) as i64);
            s.int(i64::from(index));
            unsafe { (api().rawset)(s.0, table) };
        }
        edges.push([(u - 1) as u32, (v - 1) as u32]);
    }
    s.set(state, c"edges");
    edges
}

fn lines(s: S, state: c_int, wire: c_int, vertices: c_int) {
    s.method(wire, c"Clear", 0, |_| 0);
    let add = s.field(wire, c"AddLine");
    let edges = s.field(state, c"edges");
    let mut u = 0;
    each(s, edges, |entry| {
        let v = s.number(entry) as c_int;
        if u == 0 {
            u = v;
        } else {
            s.dup(add);
            s.dup(wire);
            unsafe {
                (api().rawgeti)(s.0, vertices, u);
                (api().rawgeti)(s.0, vertices, v);
                (api().call)(s.0, 3, 0);
            }
            u = 0;
        }
    });
    s.pop(2);
}

fn active(s: S) -> Option<(c_int, c_int, c_int)> {
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) != T_TABLE {
        return None;
    }
    let wire = s.field(state, c"wire");
    (s.kind(wire) != T_NIL).then(|| (state, wire, s.field(state, c"vertices")))
}

pub(super) fn preview(s: S, edits: &[(u32, [f32; 3])]) {
    if let Some((state, wire, vertices)) = active(s) {
        for &(i, v) in edits {
            set_vertex(s, vertices, i64::from(i) + 1, v);
        }
        lines(s, state, wire, vertices);
    }
}

pub(super) fn opacity(s: S, value: f32) {
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) == T_TABLE {
        let wire = s.field(state, c"wire");
        if s.kind(wire) != T_NIL {
            s.num(1. - f64::from(value) / 100.);
            s.set(wire, c"Transparency");
        }
    }
}

fn frame(s: S, state: c_int) -> Option<[f32; 12]> {
    s.truncate(state);
    let wire = s.field(state, c"wire");
    if s.kind(wire) == T_NIL {
        return None;
    }
    let cf = s.field(s.field(state, c"handle"), c"CFrame");
    let world = s.method(cf, c"ToWorldSpace", 1, |s| {
        s.field(wire, c"CFrame");
        1
    });
    Some(read_cframe(s, world))
}

pub(super) fn moved(s: S, state: c_int) {
    if let Some(frame) = frame(s, state) {
        let request = s.number(s.field(state, c"request")) as u64;
        send(
            request,
            Message::AccessoryFitState(Update::CageFrame(frame)),
        );
    }
}

// Only commit the touched points on release. The wire uses scaled coordinates,
// while the cloned WrapLayer must retain the original mesh's local units.
pub(super) fn edit(s: S, edits: &[(u32, [f32; 3])], scaled: bool, reset: Option<AccessoryCage>) {
    let Some((state, wire, vertices)) = active(s) else {
        return;
    };
    let handle = s.field(state, c"handle");
    let layer = by_class(s, handle, "WrapLayer");
    let resize = scale(s, handle, layer, scaled);
    let kind = s.field(state, c"kind");
    let source = if reset.is_some() {
        by_class(s, s.field(state, c"source"), "WrapLayer")
    } else {
        layer
    };
    let raw = s.method(source, c"GetVertices", 1, |s| {
        s.dup(kind);
        1
    });
    for &(i, v) in edits {
        let index = i64::from(i) + 1;
        set_vertex(s, raw, index, resize(v, true));
        set_vertex(s, vertices, index, v);
    }
    s.method(layer, c"ModifyVertices", 0, |s| {
        s.dup(kind);
        s.dup(raw);
        2
    });
    let restored = reset.map(|side| {
        let positions = positions(s, raw, vertices, resize);
        Update::ResetCage(side, positions)
    });
    lines(s, state, wire, vertices);
    if let Some(update) = restored {
        let request = s.number(s.field(state, c"request")) as u64;
        send(request, Message::AccessoryFitState(update));
    }
    snapshot::refresh(s, state);
}

fn positions(
    s: S,
    raw: c_int,
    vertices: c_int,
    resize: impl Fn([f32; 3], bool) -> [f32; 3],
) -> Vec<[f32; 3]> {
    let mut positions = Vec::with_capacity(unsafe { (api().objlen)(s.0, raw) } as usize);
    each(s, raw, |vertex| {
        let v = read_vec3(s, vertex, [c"X", c"Y", c"Z"]);
        let p = resize(v, false);
        positions.push(p);
        if raw != vertices || p != v {
            set_vertex(s, vertices, positions.len() as i64, p);
        }
    });
    positions
}

pub(super) fn show(s: S, side: Option<AccessoryCage>, value: f32, scaled: bool) {
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) != T_TABLE {
        return;
    }
    let old = s.field(state, c"wire");
    if s.kind(old) != T_NIL {
        s.method(old, c"Destroy", 0, |_| 0);
        for key in [c"wire", c"vertices", c"kind", c"edges"] {
            unsafe { (api().pushnil)(s.0) };
            s.set(state, key);
        }
    }
    let Some(side) = side else { return };
    s.truncate(state);
    let handle = s.field(state, c"handle");
    let layer = by_class(s, handle, "WrapLayer");
    let resize = scale(s, handle, layer, scaled);
    let (key, origin) = match side {
        AccessoryCage::Inner => (c"Inner", c"ReferenceOrigin"),
        AccessoryCage::Outer => (c"Outer", c"CageOrigin"),
    };
    let kind = s.field(s.field(s.global(c"Enum"), c"CageType"), key);
    let vertices = s.method(layer, c"GetVertices", 1, |s| {
        s.dup(kind);
        1
    });
    let positions = positions(s, vertices, vertices, resize);
    s.dup(kind);
    s.set(state, c"kind");
    s.dup(vertices);
    s.set(state, c"vertices");
    let wire = named(s, "WireframeHandleAdornment", "WireframeMeshView");
    s.dup(handle);
    s.set(wire, c"Adornee");
    let offset = s.field(layer, origin);
    if !scaled {
        // Legacy WrapUtil composes origin * part.CFrame in world space.
        let frame = s.field(handle, c"CFrame");
        let world = s.method(offset, c"ToWorldSpace", 1, |s| {
            s.dup(frame);
            1
        });
        s.method(frame, c"ToObjectSpace", 1, |s| {
            s.dup(world);
            1
        });
    }
    s.set(wire, c"CFrame");
    if !scaled {
        s.int(2);
        s.set(wire, c"Thickness");
    }
    push_with(s, 0, &Value::Color3([140. / 255., 65. / 255., 168. / 255.]));
    s.set(wire, c"Color3");
    s.truncate(wire);
    let faces = s.method(layer, c"GetFaces", 1, |s| {
        s.dup(kind);
        1
    });
    let edges = topology(s, state, faces);
    lines(s, state, wire, vertices);
    s.dup(wire);
    s.set(state, c"wire");
    opacity(s, value);
    parent(s, wire, s.field(state, c"model"));
    if let Some(frame) = frame(s, state) {
        let request = s.number(s.field(state, c"request")) as u64;
        let points = AccessoryPoints {
            side,
            frame,
            scaled,
            vertices: positions,
            edges,
        };
        send(
            request,
            Message::AccessoryFitState(Update::Points(Box::new(points))),
        );
    }
}
