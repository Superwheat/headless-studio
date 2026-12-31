//! RigSerialization.readCurve. Preserve the individual channels of a CurveAnimation.
use super::*;
use avatar::{each, is_a, name};
use serde_json::{Value as Json, json};

fn channel(s: S, curve: c_int, index: usize) -> Option<Json> {
    let rotation = is_a(s, curve, "RotationCurve");
    if !rotation && !is_a(s, curve, "FloatCurve") {
        return None;
    }
    let parent = s.field(curve, c"Parent");
    let axis = name(s, curve);
    let (track, kind) = if rotation {
        (name(s, parent), "quaternion")
    } else if is_a(s, parent, "Vector3Curve") {
        (name(s, s.field(parent, c"Parent")), "position")
    } else if is_a(s, parent, "EulerRotationCurve") {
        (name(s, s.field(parent, c"Parent")), "rotation")
    } else if name(s, parent) == "FaceControls" {
        (axis.clone(), "facs")
    } else {
        (name(s, parent), "number")
    };
    let mut keys = Vec::new();
    each(s, s.method(curve, c"GetKeys", 1, |_| 0), |key| {
        let time = s.number(s.field(key, c"Time"));
        let mode = name(s, s.field(key, c"Interpolation"));
        let mut sample = json!({"time":time,"mode":mode});
        let value = s.field(key, c"Value");
        if rotation {
            sample["rotation"] = json!(read_cframe(s, value));
        } else {
            sample["value"] = json!(s.number(value));
        }
        s.pop(1);
        for (field, name) in [(c"LeftTangent", "left"), (c"RightTangent", "right")] {
            let slope = s.field(key, field);
            if s.kind(slope) != T_NIL {
                sample[name] = json!(s.number(slope));
            }
            s.pop(1);
        }
        keys.push(sample);
    });
    if keys.is_empty() {
        return None;
    }
    let order = if kind == "rotation" {
        name(s, s.field(parent, c"RotationOrder"))
    } else {
        String::new()
    };
    Some(json!({"index":index,"track":track,"kind":kind,"axis":axis,"keys":keys,"order":order}))
}

pub(super) fn read(l: L, request: u64, id: u64, error: &str) {
    let mut reply = None;
    let result = run(l, |t| {
        let s = S(t);
        let base = s.top();
        let edit = s.method(s.service(c"RunService"), c"IsEdit", 1, |_| 0);
        if unsafe { (api().toboolean)(t, edit) } == 0 {
            raise(s, error);
        }
        s.truncate(base);
        let clip = instance_with(s, s.field(REGISTRY, c"renium.objs"), id);
        if !is_a(s, clip, "CurveAnimation") {
            return;
        }
        let mut channels = Vec::new();
        let mut markers = Vec::new();
        let mut index = 0;
        each(s, s.method(clip, c"GetDescendants", 1, |_| 0), |child| {
            // Markers are regenerated after channel edits and never count as a scalar axis.
            if is_a(s, child, "MarkerCurve") && id_of(s, s.field(child, c"Parent")) == id {
                let label = name(s, child);
                each(s, s.method(child, c"GetMarkers", 1, |_| 0), |key| {
                    let time = s.number(s.field(key, c"Time"));
                    let value = s.text(s.field(key, c"Value")).unwrap_or_default();
                    markers.push(json!([time, label, value]));
                });
                return;
            }
            index += 1;
            if let Some(data) = channel(s, child, index) {
                channels.push(data);
            }
        });
        let looped = unsafe { (api().toboolean)(t, s.field(clip, c"Loop")) } != 0;
        let priority = name(s, s.field(clip, c"Priority"));
        reply = Some(
            json!({"kind":"clip","name":name(s,clip),"looped":looped,
            "priority":priority,"curve":true,"channels":channels,"markers":markers,"frames":[]})
            .to_string(),
        );
    });
    match (result, reply) {
        (Err(e), _) => fail(request, &e),
        (_, Some(json)) => send(request, renium_ipc::Message::Animation { json: &json }),
        _ => execute(
            l,
            request,
            Job::Lua {
                name: "animation",
                args: json!({"action":"read","id":id,"runningError":error}).to_string(),
                raw: Raw(Vec::new()),
            },
        ),
    }
}
