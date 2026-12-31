//! AdaptiveAnimationRoot uses one HumanoidRigDescription and its hand descriptors.
use super::*;
use avatar::{by_class, each, is_a, name, named, parent};
use renium_ipc::{RigQuery, RigValue};
use serde_json::{Value as Json, json};

mod body;
mod hand;

fn model(s: S, item: c_int) -> c_int {
    if is_a(s, item, "Model") {
        return item;
    }
    s.method(item, c"FindFirstAncestorOfClass", 1, |s| {
        s.str("Model");
        1
    })
}

fn within(s: S, item: c_int, root: c_int) -> bool {
    let result = s.method(item, c"IsDescendantOf", 1, |s| {
        s.dup(root);
        1
    });
    let yes = unsafe { (api().toboolean)(s.0, result) } != 0;
    s.pop(1);
    yes
}

fn rig_label(s: S, name: &str) -> c_int {
    let labels = s.field(s.global(c"Enum"), c"RigLabel");
    with_cstr(name, |key| s.field(labels, key))
}

fn mappings(s: S, item: c_int, labels: &[String], out: &mut Vec<Json>) {
    let descriptor = id_of(s, item);
    let base = s.top();
    for label in labels {
        let key = rig_label(s, label);
        let joint = s.method(item, c"GetJoint", 1, |s| {
            s.dup(key);
            1
        });
        if s.kind(joint) != T_NIL {
            out.push(json!({"descriptor":descriptor,"label":label,"id":id_of(s,joint)}));
        }
        s.truncate(base);
    }
}

fn state(s: S, query: &RigQuery) -> Json {
    require_edit(s);
    let objs = s.field(REGISTRY, c"renium.objs");
    let mut selected = Vec::new();
    let mut descriptor = None;
    let selection = s.method(s.service(c"Selection"), c"Get", 1, |_| 0);
    each(s, selection, |item| {
        let id = id_of(s, item);
        selected.push(id);
        if descriptor.is_none()
            && (is_a(s, item, "HumanoidRigDescription") || is_a(s, item, "DigitsRigDescription"))
        {
            descriptor = Some(id);
        }
    });
    s.truncate(objs);
    // useSelectedRigDescriptor.find keeps the descriptor while picking joints inside its rig.
    if descriptor.is_none()
        && !selected.is_empty()
        && let Some(previous) = query.previous
    {
        s.int(previous as i64);
        unsafe { (api().rawget)(s.0, objs) };
        if s.kind(-1) != T_NIL {
            let rig = model(s, s.top());
            if s.kind(rig) != T_NIL && !is_a(s, rig, "Workspace") {
                let id = id_of(s, rig);
                if selected.iter().all(|&item| {
                    s.truncate(rig);
                    item == id || within(s, instance_with(s, objs, item), rig)
                }) {
                    descriptor = Some(previous);
                }
            }
        }
        s.truncate(objs);
    }
    let Some(target) = descriptor.or_else(|| selected.first().copied()) else {
        return json!({});
    };
    let target = instance_with(s, objs, target);
    let rig = model(s, target);
    if s.kind(rig) == T_NIL || is_a(s, rig, "Workspace") {
        return json!({});
    }
    let humanoid = by_class(s, rig, "Humanoid");
    let hrd = if descriptor.is_none() {
        by_class(s, rig, "HumanoidRigDescription")
    } else if is_a(s, target, "DigitsRigDescription") {
        s.field(target, c"Parent")
    } else {
        target
    };
    let mut state = json!({"model":id_of(s, rig),"humanoid":s.kind(humanoid)!=T_NIL});
    if !is_a(s, hrd, "HumanoidRigDescription") {
        return state;
    }
    state["hrd"] = json!(id_of(s, hrd));
    if descriptor.is_none() {
        return state;
    }
    state["descriptor"] = json!(descriptor);
    let hands = emulation::plugin_flag(s.0, "AdaptiveAnimationHandRigQoL");
    state["hand_pose"] = json!(hands);
    state["initialize"] =
        json!((hands || !is_a(s, target, "DigitsRigDescription")) && first_use(s, hrd));
    let base = s.top();
    let mut mapped = Vec::new();
    mappings(s, hrd, &query.body, &mut mapped);
    let children = s.method(hrd, c"GetChildren", 1, |_| 0);
    each(s, children, |child| {
        if is_a(s, child, "DigitsRigDescription") {
            let side = name(s, s.field(child, c"Side"));
            let id = id_of(s, child);
            state["hands"][&side] = json!(id);
            if descriptor == Some(id) {
                state["hand"] = json!(side);
            }
            mappings(s, child, &query.hand, &mut mapped);
        }
    });
    state["mapped"] = Json::Array(mapped);
    s.truncate(base);
    let first = selected.first().copied();
    if first == descriptor {
        return state;
    }
    let mut picked = None;
    each(s, s.method(rig, c"GetDescendants", 1, |_| 0), |joint| {
        if picked.is_some() {
            return;
        }
        let part = if is_a(s, joint, "Motor6D") {
            s.field(joint, c"Part1")
        } else if is_a(s, joint, "AnimationConstraint") {
            let attachment = s.field(joint, c"Attachment1");
            if s.kind(attachment) == T_NIL {
                joint
            } else {
                s.field(attachment, c"Parent")
            }
        } else if is_a(s, joint, "Bone") {
            joint
        } else {
            return;
        };
        let joint = id_of(s, joint);
        if first == Some(joint) || (s.kind(part) != T_NIL && first == Some(id_of(s, part))) {
            picked = Some(joint);
        }
    });
    state["selected"] = json!(picked);
    state
}

pub(super) fn query(l: L, request: u64, query: &RigQuery) {
    let mut json = String::new();
    match run(l, |t| {
        let mut data = state(S(t), query);
        if data.get("descriptor").is_none() {
            data["empty_refactor"] = json!(emulation::plugin_flag(
                t,
                "AdaptiveAnimationEmptyStateRefactor"
            ));
            data["large_create"] = json!(emulation::plugin_flag(
                t,
                "AdaptiveAnimationLargerCreateButton"
            ));
        }
        json = data.to_string();
    }) {
        Ok(()) => send(request, renium_ipc::Message::Animation { json: &json }),
        Err(e) => fail(request, &e),
    }
}

fn require_edit(s: S) {
    let base = s.top();
    let check = s.method(s.service(c"RunService"), c"IsEdit", 1, |_| 0);
    if unsafe { (api().toboolean)(s.0, check) } == 0 {
        raise(s, "Rig mapping is only available in edit mode");
    }
    s.truncate(base);
}

fn first_use(s: S, hrd: c_int) -> bool {
    let v = s.method(hrd, c"GetAttribute", 1, |s| {
        s.str("RBX_AutoRun");
        1
    });
    let missing = s.kind(v) == T_NIL;
    s.pop(1);
    missing
}

fn ensure_hand(s: S, objs: c_int, hrd: c_int, wrist: &str, action: &RigValue) {
    let auto = !matches!(action, RigValue::EnsureHand);
    let side = match wrist {
        "LeftWrist" => "Left",
        "RightWrist" => "Right",
        _ => raise(s, "Expected a wrist label"),
    };
    let key = rig_label(s, wrist);
    let joint = s.method(hrd, c"GetJoint", 1, |s| {
        s.dup(key);
        1
    });
    let joint = (s.kind(joint) != T_NIL).then(|| id_of(s, joint));
    if auto && joint.is_none() {
        return;
    }
    s.truncate(hrd);
    let mut existing = None;
    each(s, s.method(hrd, c"GetChildren", 1, |_| 0), |child| {
        if is_a(s, child, "DigitsRigDescription") && name(s, s.field(child, c"Side")) == side {
            existing = Some(id_of(s, child));
        }
    });
    let id = existing.unwrap_or_else(|| {
        let item = named(s, "DigitsRigDescription", &format!("{side}HandDescription"));
        let sides = s.field(s.global(c"Enum"), c"DigitsRigDescriptionSide");
        with_cstr(side, |key| s.field(sides, key));
        s.set(item, c"Side");
        parent(s, item, hrd);
        id_of(s, item)
    });
    s.truncate(hrd);
    if (auto || existing.is_none())
        && let Some(joint) = joint
    {
        let mapped = hand::setup(s, objs, id, joint, side);
        if matches!(action, RigValue::AutoInitialize) {
            let item = instance_with(s, objs, id);
            if mapped {
                hand::enforce(s, item);
            } else if existing.is_none() {
                s.method(item, c"Destroy", 0, |_| 0);
            }
            s.truncate(hrd);
        }
    }
    if !auto {
        set_selection(s, objs, &[id]);
    }
}

pub(super) fn auto_all(s: S, model: c_int, hands: bool) {
    let objs = s.field(REGISTRY, c"renium.objs");
    let hrd = avatar::new_instance(s, "HumanoidRigDescription");
    parent(s, hrd, model);
    body::setup(s, objs, hrd);
    if hands {
        for wrist in ["LeftWrist", "RightWrist"] {
            s.truncate(hrd);
            ensure_hand(s, objs, hrd, wrist, &RigValue::AutoMapHand);
        }
    }
}

pub(super) fn set(s: S, objs: c_int, descriptor: u64, label: &str, value: &RigValue) {
    require_edit(s);
    let item = instance_with(s, objs, descriptor);
    if !within(s, item, s.global(c"workspace")) {
        raise(s, "Rig descriptor is no longer in the workspace");
    }
    let (method, argument) = match value {
        RigValue::EnsureHand | RigValue::AutoMapHand => {
            return ensure_hand(s, objs, item, label, value);
        }
        RigValue::AutoSize => return body::automatic_size(s, item),
        RigValue::AutoInitialize => {
            if !first_use(s, item) {
                return;
            }
            body::setup(s, objs, item);
            body::enforce(s, objs, item);
            if emulation::plugin_flag(s.0, "AdaptiveAnimationHandRigQoL") {
                for wrist in ["LeftWrist", "RightWrist"] {
                    ensure_hand(s, objs, item, wrist, value);
                }
            }
            body::clear(s, item);
            body::automatic_size(s, item);
            s.method(item, c"SetAttribute", 0, |s| {
                s.str("RBX_AutoRun");
                unsafe { (api().pushboolean)(s.0, 1) };
                2
            });
            return;
        }
        RigValue::EnforceTpose if is_a(s, item, "DigitsRigDescription") => {
            return hand::enforce(s, item);
        }
        RigValue::AutoMapBody => return body::setup(s, objs, item),
        RigValue::EnforceTpose => return body::enforce(s, objs, item),
        RigValue::Joint(Some(id)) => (c"SetJoint", instance_with(s, objs, *id)),
        RigValue::Joint(None) => (c"SetJoint", push_with(s, objs, &Value::Nil)),
        RigValue::Size(size) => (c"SetJointSize", s.num((*size).into())),
        RigValue::ResetTpose => (
            c"SetTposeAdjustment",
            s.field(s.global(c"CFrame"), c"identity"),
        ),
    };
    let key = rig_label(s, label);
    s.method(item, method, 0, |s| {
        s.dup(key);
        s.dup(argument);
        2
    });
}
