//! UGCValidation BoundsCalculator and AutoSetupUtils #0-1. Retain two corners
//! per mesh between asynchronous reads. Editable meshes never enter Workspace.
use super::*;
use renium_ipc::AVATAR_R15_PARTS as LIMBS;
type V = [f32; 3];
const GROUPS: [(&CStr, usize, usize); 6] = [
    (c"DynamicHead", 0, 1),
    (c"Torso", 1, 3),
    (c"LeftLeg", 3, 6),
    (c"RightLeg", 6, 9),
    (c"LeftArm", 9, 12),
    (c"RightArm", 12, 15),
];
const TYPES: [&CStr; 3] = [c"Classic", c"ProportionsNormal", c"ProportionsSlender"];

#[derive(Clone, Copy)]
struct Bounds(V, V);
impl Bounds {
    fn empty() -> Self {
        Self([f32::INFINITY; 3], [f32::NEG_INFINITY; 3])
    }
    fn add(&mut self, p: V) {
        for (i, x) in p.into_iter().enumerate() {
            self.0[i] = self.0[i].min(x);
            self.1[i] = self.1[i].max(x);
        }
    }
    fn size(self) -> V {
        std::array::from_fn(|i| self.1[i] - self.0[i])
    }
}

// Walk from LowerTorso outward. Reconstruct the rest pose from matching rig
// attachments so animation and the imported model's world rotation cancel.
const HIERARCHY: [(usize, usize, &str); 15] = [
    (2, 2, ""),
    (1, 2, "Waist"),
    (0, 1, "Neck"),
    (3, 2, "LeftHip"),
    (4, 3, "LeftKnee"),
    (5, 4, "LeftAnkle"),
    (6, 2, "RightHip"),
    (7, 6, "RightKnee"),
    (8, 7, "RightAnkle"),
    (9, 1, "LeftShoulder"),
    (10, 9, "LeftElbow"),
    (11, 10, "LeftWrist"),
    (12, 1, "RightShoulder"),
    (13, 12, "RightElbow"),
    (14, 13, "RightWrist"),
];

fn rest_frame(s: S, model: c_int, part: c_int, i: usize) -> c_int {
    let (_, parent, joint) = HIERARCHY[i];
    if joint.is_empty() {
        return translation(s, [0.; 3]);
    }
    let key = format!("{joint}RigAttachment");
    let from = find(s, find(s, model, LIMBS[parent]), &key);
    let to = find(s, part, &key);
    if s.kind(from) == T_NIL || s.kind(to) == T_NIL {
        return s.field(part, c"CFrame");
    }
    let row = with_cstr(LIMBS[parent], |k| s.field(2, k));
    let frame = s.method(s.field(row, c"frame"), c"ToWorldSpace", 1, |s| {
        s.field(from, c"CFrame");
        1
    });
    let inverse = s.method(s.field(to, c"CFrame"), c"Inverse", 1, |_| 0);
    s.method(frame, c"ToWorldSpace", 1, |s| {
        s.dup(inverse);
        1
    })
}

pub(super) fn measure(s: S, request: u64, i: usize) {
    s.truncate(2);
    let model = s.field(2, c"sizedBody");
    if i < LIMBS.len() {
        let part = find(s, model, LIMBS[HIERARCHY[i].0]);
        if is_a(s, part, "MeshPart") {
            s.int(i as i64);
            s.set(2, c"limb");
            let mesh = s.field(part, c"MeshContent");
            service_call(
                s,
                request,
                2,
                s.service(c"AssetService"),
                c"CreateEditableMeshAsync",
                &[mesh],
                measured,
            );
            return;
        }
    }
    s.int(1);
    s.set(2, c"inserting");
    insert(s, 2, model);
    clear(s);
    reply(request, Update::Inserted);
}

unsafe extern "C-unwind" fn measured(l: L) -> c_int {
    let s = S(l);
    let request = s.number(1) as u64;
    let ok = unsafe { (api().toboolean)(l, 3) } != 0 && s.kind(4) != T_NIL;
    if active(s, request).is_none() {
        if ok {
            s.method(4, c"Destroy", 0, |_| 0);
        }
        return 0;
    }
    if !ok {
        // A missing mesh uses the bounding-box fallback. An insertion exception
        // inside that continuation is terminal, never a second insertion.
        if s.kind(s.field(2, c"inserting")) != T_NIL {
            end_recording(s, 2, c"Cancel");
            clear(s);
            reply(request, Update::Failed(s.text(4).unwrap_or_default()));
            return 0;
        }
        measure(s, request, LIMBS.len());
        return 0;
    }
    let i = s.number(s.field(2, c"limb")) as usize;
    s.truncate(4);
    let model = s.field(2, c"sizedBody");
    let limb = LIMBS[HIERARCHY[i].0];
    let part = find(s, model, limb);
    let size = vector(s, part, c"Size");
    let mesh = vector(s, part, c"MeshSize");
    let row = table(s);
    let frame = rest_frame(s, model, part, i);
    s.dup(frame);
    s.set(row, c"frame");
    s.truncate(row);
    let cf = read_cframe(s, s.field(row, c"frame"));
    let verts = s.method(
        s.service(c"UGCValidationService"),
        c"GetEditableMeshVerts",
        1,
        |s| {
            s.dup(4);
            1
        },
    );
    s.method(4, c"Destroy", 0, |_| 0);
    let mut bounds = Bounds::empty();
    each(s, verts, |v| {
        let p = read_vec3(s, v, [c"X", c"Y", c"Z"]);
        bounds.add(std::array::from_fn(|k| {
            cf[k]
                + (0..3)
                    .map(|a| cf[3 + k * 3 + a] * p[a] * (size[a] / mesh[a]))
                    .sum::<f32>()
        }));
    });
    s.truncate(row);
    if !bounds.0.iter().all(|v| v.is_finite()) {
        measure(s, request, LIMBS.len());
        return 0;
    }
    for (field, p) in [(c"lo", bounds.0), (c"hi", bounds.1)] {
        push_with(s, 0, &Value::Vector3(p));
        s.set(row, field);
        s.truncate(row);
    }
    with_cstr(limb, |key| s.set(2, key));
    measure(s, request, i + 1);
    0
}

pub(super) struct Size {
    factor: f32,
    kind: usize,
    error: Option<&'static str>,
}

pub(super) fn compute(s: S, state: c_int, model: c_int) -> Option<Size> {
    if s.kind(s.field(state, c"sizedBody")) == T_NIL {
        return None;
    }
    let service = s.service(c"AvatarCreationService");
    let rules = s.method(service, c"GetValidationRules", 1, |_| 0);
    let parts = s.field(rules, c"BodyPartRules");
    let types = s.field(s.global(c"Enum"), c"AssetType");
    let mut windows = [(0f32, f32::INFINITY); 3];
    let mut normal = [[[0.; 3]; 2]; 6];
    let mut full = [Bounds::empty(); 2];
    let mut complete = true;
    for (j, (class, start, end)) in GROUPS
        .into_iter()
        .chain([(c"FullBody", 15, 15)])
        .enumerate()
    {
        s.truncate(types);
        let mut group = [Bounds::empty(); 2];
        for &limb in &LIMBS[start..end] {
            let row = with_cstr(limb, |key| s.field(state, key));
            if s.kind(row) == T_NIL {
                complete = false;
                break;
            }
            for p in [vector(s, row, c"lo"), vector(s, row, c"hi")] {
                for b in group.iter_mut().chain(full.iter_mut()) {
                    b.add(p);
                }
            }
            let part = find(s, model, limb);
            each(s, s.method(part, c"GetChildren", 1, |_| 0), |a| {
                if is_a(s, a, "Attachment") && name(s, a).ends_with("RigAttachment") {
                    let world = s.method(s.field(row, c"frame"), c"PointToWorldSpace", 1, |s| {
                        s.field(a, c"Position");
                        1
                    });
                    let p = read_vec3(s, world, [c"X", c"Y", c"Z"]);
                    group[1].add(p);
                    full[1].add(p);
                }
            });
            s.truncate(types);
        }
        let rule = if j < 6 {
            s.field(types, class);
            unsafe { (api().rawget)(s.0, parts) };
            s.top()
        } else {
            group = full;
            s.field(rules, c"FullBodyRules")
        };
        let bounds = s.field(rule, c"Bounds");
        let [mesh, outer] = group.map(Bounds::size);
        for (k, key) in TYPES.into_iter().enumerate() {
            s.truncate(bounds);
            let sizes = s.field(bounds, key);
            if s.kind(sizes) == T_NIL {
                windows[k].1 = 0.;
                continue;
            }
            let min = vector(s, sizes, c"MinSize");
            let max = vector(s, sizes, c"MaxSize");
            if j < 6 && k == 1 {
                normal[j] = [min, max];
            }
            for a in 0..3 {
                windows[k].0 = windows[k].0.max(min[a] / mesh[a] + 0.00005);
                windows[k].1 = windows[k].1.min(max[a] / outer[a] - 0.00005);
            }
        }
    }
    if complete
        && let Some((kind, scale)) = windows
            .into_iter()
            .enumerate()
            .filter(|(_, (lo, hi))| lo <= hi && *hi > 0.)
            .map(|(i, (lo, hi))| (i, 1f32.clamp(lo, hi)))
            .min_by(|a, b| (1. - a.1).abs().total_cmp(&(1. - b.1).abs()))
    {
        return Some(Size {
            factor: scale.recip(),
            kind,
            error: None,
        });
    }
    let [min, max] = [0, 1].map(|i| {
        let [head, torso, leg, _, arm, _] = normal.map(|row| row[i]);
        [
            2. * arm[0] + torso[0],
            head[1] + torso[1] + leg[1],
            head[2].max(arm[2]).max(leg[2]).max(torso[2]),
        ]
    });
    let dims = read_vec3(
        s,
        s.method(model, c"GetBoundingBox", 2, |_| 0),
        [c"X", c"Y", c"Z"],
    );
    let lo = (0..3).map(|i| dims[i] / max[i]).fold(0., f32::max);
    let hi = (0..3)
        .map(|i| dims[i] / min[i])
        .fold(f32::INFINITY, f32::min);
    let factor = if lo <= 1. && hi >= 1. {
        1.
    } else {
        (lo + hi) * 0.5
    };
    let error = if hi - 0.001 < lo + 0.001 && factor != 1. {
        "There is no scale in which the model fits within the min and max bounding boxes."
    } else {
        "NoValidScaleError"
    };
    Some(Size {
        factor,
        kind: 1,
        error: Some(error),
    })
}

fn value(s: S, node: c_int, key: &str, class: &str, v: Value) {
    let top = s.top();
    let mut obj = find(s, node, key);
    if !is_a(s, obj, class) {
        if s.kind(obj) != T_NIL {
            s.method(obj, c"Destroy", 0, |_| 0);
        }
        obj = named(s, class, key);
        parent(s, obj, node);
    }
    push_with(s, 0, &v);
    s.set(obj, c"Value");
    s.truncate(top);
}

pub(super) fn apply(s: S, model: c_int, size: Size) {
    let Size {
        factor,
        kind,
        error,
    } = size;
    let hum = by_class(s, model, "Humanoid");
    let root = find(s, model, "HumanoidRootPart");
    if s.kind(hum) == T_NIL || s.kind(root) == T_NIL || !factor.is_finite() || factor <= 0. {
        return;
    }
    let children = s.method(model, c"GetChildren", 1, |_| 0);
    let descendants = s.method(model, c"GetDescendants", 1, |_| 0);
    let primary = s.field(model, c"PrimaryPart");
    // Stage ScaleTo with only Humanoid parented. The output parts already
    // have imported sizes, so only the return to unit scale should move them.
    let detach = s.dup(children);
    each(s, detach, |part| {
        push_with(s, 0, &Value::Nil);
        s.set(part, c"Parent");
    });
    parent(s, hum, model);
    s.method(model, c"ScaleTo", 0, |s| {
        s.num(factor as f64);
        1
    });
    push_with(s, 0, &Value::Vector3([2. * factor, 2. * factor, factor]));
    s.set(root, c"Size");
    let nested = emulation::flag(
        s.0,
        c"GetFastFlag",
        "AvatarPreviewerNestedBoneOriginalPositionFix",
    );
    s.dup(descendants);
    each(s, s.top(), |item| {
        if is_a(s, item, "BasePart") {
            let dims = vector(s, item, c"Size").map(|x| x / factor);
            value(
                s,
                item,
                "OriginalSize",
                "Vector3Value",
                Value::Vector3(dims),
            );
            if name(s, item) != "HumanoidRootPart" && is_a(s, item, "MeshPart") {
                value(
                    s,
                    item,
                    "AvatarPartScaleType",
                    "StringValue",
                    Value::Text(TYPES[kind].to_string_lossy().into_owned()),
                );
            }
        } else if is_a(s, item, "Attachment") {
            let p = if nested {
                let base = s.method(item, c"FindFirstAncestorWhichIsA", 1, |s| {
                    s.str("BasePart");
                    1
                });
                if s.kind(base) == T_NIL {
                    return;
                }
                let pos = s.method(s.field(base, c"CFrame"), c"PointToObjectSpace", 1, |s| {
                    s.field(item, c"WorldPosition");
                    1
                });
                read_vec3(s, pos, [c"X", c"Y", c"Z"])
            } else {
                vector(s, item, c"Position")
            };
            value(
                s,
                item,
                "OriginalPosition",
                "Vector3Value",
                Value::Vector3(p.map(|x| x / factor)),
            );
        }
    });
    s.dup(children);
    each(s, s.top(), |part| parent(s, part, model));
    s.dup(primary);
    s.set(model, c"PrimaryPart");
    s.method(model, c"SetAttribute", 0, |s| {
        s.str("RBX_AutoSetup_OriginalScale");
        s.num(factor as f64);
        2
    });
    if let Some(error) = error {
        s.method(model, c"SetAttribute", 0, |s| {
            s.str("RBX_AutoSetup_ScaleErrorList");
            s.str(&format!("[\"{error}\"]"));
            2
        });
    }
    s.truncate(primary);
    let wraps = table(s);
    if emulation::flag(s.0, c"GetFastFlag", "IgnoreLayeredClothingHandleScale") {
        s.dup(descendants);
        each(s, s.top(), |layer| {
            if is_a(s, layer, "WrapLayer") {
                s.dup(layer);
                s.field(layer, c"Parent");
                unsafe { (api().rawset)(s.0, wraps) };
                push_with(s, 0, &Value::Nil);
                s.set(layer, c"Parent");
            }
        });
    }
    s.method(model, c"ScaleTo", 0, |s| {
        s.int(1);
        1
    });
    s.truncate(wraps);
    unsafe { (api().pushnil)(s.0) };
    while unsafe { (api().next)(s.0, wraps) } != 0 {
        s.set(wraps + 1, c"Parent");
    }
    value(
        s,
        hum,
        "BodyProportionScale",
        "NumberValue",
        Value::Integer(i64::from(kind == 2)),
    );
    value(
        s,
        hum,
        "BodyTypeScale",
        "NumberValue",
        Value::Integer(i64::from(kind != 0)),
    );
}
