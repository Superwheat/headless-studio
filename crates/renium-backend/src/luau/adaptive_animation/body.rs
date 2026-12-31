//! AdaptiveAnimationTools.Automapper. Label and joint order matter for equal scores.
use super::*;

// Utils.bodyRigLabels order. Right limbs share the left limb's token list.
#[rustfmt::skip]
const LABELS: [(&str, [f32; 2], &str); 22] = [
    ("Root", [0., 0.199], "root torso lower-torso waist hips pelvis"),
    ("Waist", [0., 0.431], "chest"),
    ("Spine", [0., 0.55], "spine"),
    ("Chest", [0., 0.669], "upper-torso torso spine upper-chest chest"),
    ("Neck", [0., 0.896], "neck"),
    ("HeadBase", [0., 1.], "head"),
    ("LeftClavicle", [-0.075, 0.783], "shoulder clavicle collar"),
    ("LeftShoulder", [-0.365, 0.78], "shoulder arm upper-arm up-arm"),
    ("LeftElbow", [-0.722, 0.566], "lower-arm elbow fore-arm down-arm arm lo-arm"),
    ("LeftWrist", [-1., 0.385], "hand wrist"),
    ("RightClavicle", [0.075, 0.783], ""),
    ("RightShoulder", [0.365, 0.78], ""),
    ("RightElbow", [0.722, 0.566], ""),
    ("RightWrist", [1., 0.385], ""),
    ("LeftHip", [-0.182, 0.118], "leg hip upper-leg up-leg thigh"),
    ("LeftKnee", [-0.231, -0.381], "leg lower-leg knee calf down-leg lo-leg shin"),
    ("LeftAnkle", [-0.261, -0.917], "foot ankle"),
    ("LeftToeBase", [-0.266, -1.], "toe-base toe toes foot ball"),
    ("RightHip", [0.182, 0.118], ""),
    ("RightKnee", [0.231, -0.381], ""),
    ("RightAnkle", [0.261, -0.917], ""),
    ("RightToeBase", [0.266, -1.], ""),
];

struct Joint {
    id: u64,
    name: String,
    point: [f32; 2],
    parent: Option<u64>,
    owner: u64,
    depth: usize,
    descendants: usize,
}

fn side(name: &str) -> i8 {
    if name.contains("left") {
        return -1;
    }
    if name.contains("right") {
        return 1;
    }
    name.split(|c: char| c.is_ascii_punctuation() || c.is_ascii_whitespace())
        .find_map(|s| match s {
            "l" => Some(-1),
            "r" => Some(1),
            _ => None,
        })
        .unwrap_or(0)
}

fn matches_token(name: &str, token: &str) -> bool {
    if let Some((a, b)) = token.split_once('-') {
        let ordered =
            |a: &str, b: &str| name.split_once(a).is_some_and(|(_, tail)| tail.contains(b));
        ordered(a, b) || ordered(b, a)
    } else {
        name.contains(token)
    }
}

fn tokens(i: usize) -> impl Iterator<Item = &'static str> {
    LABELS[if LABELS[i].2.is_empty() { i - 4 } else { i }]
        .2
        .split_ascii_whitespace()
}

fn scores(joints: &[Joint]) -> Vec<[f64; LABELS.len()]> {
    let mut scores = vec![[0.; LABELS.len()]; joints.len()];
    let Some(first) = joints.first() else {
        return scores;
    };
    let mut frequency = HashMap::new();
    for token in (0..LABELS.len()).flat_map(tokens) {
        *frequency.entry(token).or_insert(0.) += 1.;
    }
    let mut low = first.point;
    let mut high = first.point;
    let mut prefix = first.name.as_str();
    let mut suffix = prefix;
    let mut index = HashMap::new();
    let mut children: HashMap<u64, Vec<usize>> = HashMap::new();
    for (i, j) in joints.iter().enumerate() {
        for k in 0..2 {
            low[k] = low[k].min(j.point[k]);
            high[k] = high[k].max(j.point[k]);
        }
        while !j.name.starts_with(prefix) {
            prefix = prefix
                .split_at(prefix.char_indices().next_back().unwrap().0)
                .0;
        }
        while !j.name.ends_with(suffix) {
            suffix = &suffix[suffix.chars().next().unwrap().len_utf8()..];
        }
        index.insert(j.id, i);
        children.entry(j.owner).or_default().push(i);
    }
    let mut names = Vec::with_capacity(joints.len());
    for (j, row) in joints.iter().zip(&mut scores) {
        let trimmed = &j.name[prefix.len()..];
        let name = trimmed
            .strip_suffix(suffix)
            .unwrap_or(trimmed)
            .to_ascii_lowercase();
        let len = name
            .bytes()
            .filter(u8::is_ascii_alphanumeric)
            .count()
            .max(1) as f64;
        let side = side(&name);
        let sign = |v: f32| (v > 0.) as i8 - (v < 0.) as i8;
        let [x, y] = [0, 1].map(|k| {
            if low[k] == high[k] {
                return 0.;
            }
            (-1. + 2. * (f64::from(j.point[k]) - f64::from(low[k]))
                / (f64::from(high[k]) - f64::from(low[k]))) as f32
        });
        for (i, &(_, [u, v], _)) in LABELS.iter().enumerate() {
            let best = tokens(i)
                .filter(|t| matches_token(&name, t))
                .map(|t| (1. / frequency[t]) * (1. + 0.3 * (t.len() as f64 / len)))
                .fold(0., f64::max);
            let name_score = best + if side == sign(u) { 1. } else { -1. };
            let d = f64::from(((x - u) * (x - u) + (y - v) * (y - v)).sqrt());
            let same_side = sign(u) == sign(x) || (u != 0. && x.abs() < 0.02);
            let position = (-d * d / 0.1).exp() + if same_side { 1. } else { -1. };
            row[i] = 3. * name_score + 0.5 * position;
        }
        names.push(name);
    }
    // Propagate in place, in traversal order. Motor6D's logical parent and physical children differ.
    for (k, joint) in joints.iter().enumerate() {
        for i in 0..LABELS.len() {
            let parent = match i {
                0 => None,
                6 | 10 => Some(3),
                14 | 18 => Some(0),
                _ => Some(i - 1),
            };
            if let Some(p) = parent
                && let Some(&j) = joint.parent.and_then(|id| index.get(&id))
                && (!matches!(i, 17 | 21) || tokens(p).any(|t| matches_token(&names[j], t)))
            {
                let score = scores[j][p];
                scores[k][i] *= 1. + 0.3 * score;
            }
            if !matches!(i, 5 | 9 | 13 | 17 | 21)
                && let Some(kids) = children.get(&joint.id)
            {
                let best = kids
                    .iter()
                    .map(|&j| scores[j][i + 1])
                    .fold(f64::NEG_INFINITY, f64::max);
                if best != f64::NEG_INFINITY {
                    scores[k][i] *= 1. + 0.1 * best;
                }
            }
            match i {
                0 => scores[k][i] -= 0.5 * (joint.depth - 1) as f64,
                9 | 13 => scores[k][i] += 0.05 * joint.descendants as f64,
                _ => {}
            }
        }
    }
    for (j, row) in joints.iter().zip(&mut scores) {
        if let Some(i) = LABELS.iter().position(|l| j.name == l.0) {
            row[i] += 100.;
        }
    }
    scores
}

// Automapper.setup uses the first Motor6D under Part0 as the scoring parent.
// Utils.getGlobalCoordinateFrame instead follows the motors driving Part0.
fn motor_frame(s: S, objs: c_int, frames: c_int, id: u64) -> c_int {
    let get = |id: u64| {
        s.int(id as i64);
        unsafe { (api().rawget)(s.0, frames) };
        s.top()
    };
    let base = s.top();
    let mut chain = Vec::new();
    let mut next = Some(id);
    while let Some(current) = next {
        if chain.contains(&current) {
            next = None;
            break;
        }
        if s.kind(get(current)) != T_NIL {
            break;
        }
        chain.push(current);
        let motor = instance_with(s, objs, current);
        let part = s.field(motor, c"Part0");
        if s.kind(part) == T_NIL {
            raise(s, "Motor6D.Part0 is nil");
        }
        let target = id_of(s, part);
        next = None;
        for container in [part, s.field(part, c"Parent")] {
            if s.kind(container) == T_NIL || next.is_some() {
                break;
            }
            each(s, s.method(container, c"GetChildren", 1, |_| 0), |child| {
                if next.is_none() && is_a(s, child, "Motor6D") && id_of(s, child) != current {
                    let driven = s.field(child, c"Part1");
                    if s.kind(driven) != T_NIL && id_of(s, driven) == target {
                        next = Some(id_of(s, child));
                    }
                }
            });
        }
        s.truncate(base);
    }
    let compose = |a, b| {
        s.method(a, c"ToWorldSpace", 1, |s| {
            s.dup(b);
            1
        })
    };
    for current in chain.into_iter().rev() {
        s.truncate(base);
        let motor = instance_with(s, objs, current);
        let c0 = s.field(motor, c"C0");
        let transform = s.field(motor, c"Transform");
        let world = if let Some(parent) = next {
            let c1 = s.field(instance_with(s, objs, parent), c"C1");
            let local = compose(c0, transform);
            let relative = s.method(c1, c"ToObjectSpace", 1, |s| {
                s.dup(local);
                1
            });
            compose(get(parent), relative)
        } else {
            let part = s.field(motor, c"Part0");
            compose(compose(s.field(part, c"CFrame"), c0), transform)
        };
        s.int(current as i64);
        s.dup(world);
        unsafe { (api().rawset)(s.0, frames) };
        next = Some(current);
    }
    s.truncate(base);
    get(id)
}

fn gather(
    s: S,
    objs: c_int,
    rig: c_int,
    frames: c_int,
    r15: bool,
    fixed: &mut HashMap<String, Option<u64>>,
) -> Vec<Joint> {
    let first = |class: &str| {
        s.method(rig, c"FindFirstChildWhichIsA", 1, |s| {
            s.str(class);
            unsafe { (api().pushboolean)(s.0, 1) };
            2
        })
    };
    let bone = first("Bone");
    let mixed = s.kind(bone) != T_NIL && s.kind(first("Motor6D")) != T_NIL;
    s.truncate(bone);
    let root = if mixed && !r15 {
        s.field(bone, c"Parent")
    } else {
        rig
    };
    let mut joints = Vec::new();
    let mut parents = HashMap::new();
    each(s, s.method(root, c"GetDescendants", 1, |_| 0), |item| {
        let id = id_of(s, item);
        let owner = id_of(s, s.field(item, c"Parent"));
        parents.insert(id, owner);
        s.truncate(item);
        let bone = is_a(s, item, "Bone");
        let motor = is_a(s, item, "Motor6D");
        if !bone && !motor && !is_a(s, item, "AnimationConstraint") {
            return;
        }
        let name = name(s, item);
        if let Some(slot) = fixed.get_mut(&name) {
            slot.get_or_insert(id);
        }
        if bone && mixed && r15 {
            return;
        }
        let parent = if motor {
            let part = s.field(item, c"Part0");
            if s.kind(part) == T_NIL {
                raise(s, "Motor6D.Part0 is nil");
            }
            let parent = s.method(part, c"FindFirstChildWhichIsA", 1, |s| {
                s.str("Motor6D");
                1
            });
            (s.kind(parent) != T_NIL).then(|| id_of(s, parent))
        } else {
            Some(owner)
        };
        joints.push(Joint {
            id,
            name,
            point: [0.; 2],
            parent,
            owner,
            depth: 0,
            descendants: 0,
        });
    });
    let mut descendants = HashMap::new();
    for &owner in parents.values() {
        let mut ancestor = owner;
        while let Some(&next) = parents.get(&ancestor) {
            let count = descendants.entry(ancestor).or_insert(0);
            if *count == 15 {
                break;
            }
            *count += 1;
            ancestor = next;
        }
    }
    for j in &mut joints {
        j.descendants = descendants.get(&j.id).copied().unwrap_or(0);
        let mut id = j.id;
        while let Some(&owner) = parents.get(&id) {
            j.depth += 1;
            id = owner;
        }
        // Release the descendant list and bound the VM stack for long motor chains.
        s.truncate(frames);
        let item = instance_with(s, objs, j.id);
        let frame = joint_frame(s, objs, frames, item, j.id);
        let mut p = s.field(frame, c"Position");
        let rot = s.field(frames, c"rotation");
        if s.kind(rot) != T_NIL {
            p = s.method(rot, c"PointToObjectSpace", 1, |s| {
                s.dup(p);
                1
            });
        }
        j.point = [c"X", c"Y"].map(|key| s.number(s.field(p, key)) as f32);
    }
    joints
}

pub(super) fn joint_frame(s: S, objs: c_int, frames: c_int, item: c_int, id: u64) -> c_int {
    if is_a(s, item, "Bone") {
        s.field(item, c"TransformedWorldCFrame")
    } else if is_a(s, item, "Motor6D") {
        motor_frame(s, objs, frames, id)
    } else {
        let att = s.field(item, c"Attachment1");
        if s.kind(att) == T_NIL {
            s.field(s.global(c"CFrame"), c"identity")
        } else {
            s.field(att, c"WorldCFrame")
        }
    }
}

pub(super) fn character_rotation(s: S, humanoid: c_int) -> Option<c_int> {
    if s.kind(humanoid) != T_NIL
        && emulation::plugin_flag(s.0, "AdaptiveAnimationModelRotationFix")
        && let part = s.field(humanoid, c"RootPart")
        && s.kind(part) != T_NIL
    {
        Some(s.field(s.field(part, c"CFrame"), c"Rotation"))
    } else {
        None
    }
}

fn joint(s: S, hrd: c_int, i: usize) -> c_int {
    let key = rig_label(s, LABELS[i].0);
    s.method(hrd, c"GetJoint", 1, |s| {
        s.dup(key);
        1
    })
}

fn transform(s: S, frame: c_int, op: &CStr, arg: c_int) -> c_int {
    s.method(frame, op, 1, |s| {
        s.dup(arg);
        1
    })
}

fn valid(s: S, item: c_int) -> bool {
    ["Motor6D", "Bone", "AnimationConstraint"]
        .iter()
        .any(|k| is_a(s, item, k))
}

pub(super) fn clear(s: S, hrd: c_int) -> (c_int, c_int) {
    s.truncate(hrd);
    let rig = model(s, hrd);
    let identity = s.field(s.global(c"CFrame"), c"identity");
    each(s, s.method(rig, c"GetDescendants", 1, |_| 0), |item| {
        if valid(s, item) {
            s.dup(identity);
            s.set(item, c"Transform");
        }
    });
    s.truncate(identity);
    let animator = s.method(rig, c"FindFirstChildWhichIsA", 1, |s| {
        s.str("Animator");
        unsafe { (api().pushboolean)(s.0, 1) };
        2
    });
    if s.kind(animator) != T_NIL {
        s.global(c"pcall");
        s.field(animator, c"StepAnimations");
        s.dup(animator);
        s.num(0.);
        unsafe { (api().call)(s.0, 3, 0) };
    }
    s.truncate(identity);
    (rig, identity)
}

// Constraints accumulate parent rotations in character space. Motors and bones
// use the new world frame after each adjustment, so the cache lasts one segment.
pub(super) fn enforce(s: S, objs: c_int, hrd: c_int) {
    let (rig, identity) = clear(s, hrd);
    let humanoid = by_class(s, rig, "Humanoid");
    let rotation = character_rotation(s, humanoid).unwrap_or(identity);
    s.truncate(rotation);
    let constraints = [7, 11]
        .into_iter()
        .find_map(|i| {
            s.truncate(rotation);
            let shoulder = joint(s, hrd, i);
            (s.kind(shoulder) != T_NIL).then(|| is_a(s, shoulder, "AnimationConstraint"))
        })
        .unwrap_or(false);
    s.truncate(rotation);
    unsafe { (api().createtable)(s.0, 0, 4) };
    let cache = s.top();
    let store = |key: &CStr| {
        s.set(cache, key);
        s.truncate(cache);
    };
    for (first, axis) in [
        (7, [-1., 0., 0.]),
        (11, [1., 0., 0.]),
        (14, [0., -1., 0.]),
        (18, [0., -1., 0.]),
    ] {
        s.truncate(cache);
        let target = push_with(s, objs, &Value::Vector3(axis));
        if !constraints {
            transform(s, rotation, c"VectorToWorldSpace", target);
        }
        store(c"target");
        s.dup(identity);
        store(c"parent");
        for i in first..first + 2 {
            s.truncate(cache);
            let [Some(id), Some(child_id)] = [i, i + 1].map(|index| {
                s.truncate(cache);
                let item = joint(s, hrd, index);
                (s.kind(item) != T_NIL).then(|| id_of(s, item))
            }) else {
                continue;
            };
            s.truncate(cache);
            let position = |id, save| {
                unsafe { (api().createtable)(s.0, 0, 0) };
                let frames = s.top();
                let cf = joint_frame(s, objs, frames, instance_with(s, objs, id), id);
                let pos = read_vec3(s, s.field(cf, c"Position"), [c"X", c"Y", c"Z"]);
                if save {
                    s.field(cf, c"Rotation");
                    store(c"local");
                } else {
                    s.truncate(cache);
                }
                pos
            };
            let a = position(id, true);
            let b = position(child_id, false);
            let v: [f32; 3] = std::array::from_fn(|k| b[k] - a[k]);
            let length = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            if length < 1e-6 || (constraints && length == 1e-6) {
                continue;
            }
            let direction = push_with(s, objs, &Value::Vector3(v));
            if constraints {
                let bind = transform(s, rotation, c"VectorToObjectSpace", direction);
                transform(
                    s,
                    s.field(cache, c"parent"),
                    c"VectorToWorldSpace",
                    s.field(bind, c"Unit"),
                );
            }
            store(c"from");
            s.call_global(c"CFrame", c"fromRotationBetweenVectors", 1, |s| {
                s.field(cache, c"from");
                s.field(cache, c"target");
                2
            });
            store(c"delta");
            let item = instance_with(s, objs, id);
            let delta = s.field(cache, c"delta");
            if constraints {
                s.dup(delta);
                s.set(item, c"Transform");
                transform(s, delta, c"ToWorldSpace", s.field(cache, c"parent"));
                store(c"parent");
            } else {
                let local = s.field(cache, c"local");
                let rotated = transform(s, delta, c"ToWorldSpace", local);
                transform(s, local, c"ToObjectSpace", rotated);
                s.set(item, c"Transform");
            }
        }
    }
    for (i, (label, ..)) in LABELS.into_iter().enumerate() {
        s.truncate(identity);
        let item = joint(s, hrd, i);
        let adjustment = if valid(s, item) {
            s.field(item, c"Transform")
        } else {
            identity
        };
        let key = rig_label(s, label);
        s.method(hrd, c"SetTposeAdjustment", 0, |s| {
            s.dup(key);
            s.dup(adjustment);
            2
        });
    }
    s.truncate(hrd);
}

// HrdTools.automaticSize follows Utils.bodyRigLabels order.
pub(super) fn automatic_size(s: S, hrd: c_int) {
    let sizes = [
        1.2, 1., 1., 1., 0.6, 0.4, 0.7, 0.4, 0.35, 0.2, 0.7, 0.4, 0.35, 0.2, 0.7, 0.4, 0.3, 0.25,
        0.7, 0.4, 0.3, 0.25,
    ];
    for ((label, ..), size) in LABELS.into_iter().zip(sizes) {
        s.truncate(hrd);
        let key = rig_label(s, label);
        s.method(hrd, c"SetJointSize", 0, |s| {
            s.dup(key);
            s.num(size);
            2
        });
    }
}

pub(super) fn setup(s: S, objs: c_int, hrd: c_int) {
    s.truncate(hrd);
    unsafe { (api().createtable)(s.0, 0, 0) };
    let frames = s.top();
    let rig = model(s, hrd);
    let humanoid = by_class(s, rig, "Humanoid");
    let r15 = s.kind(humanoid) != T_NIL && name(s, s.field(humanoid, c"RigType")) == "R15";
    let mut fixed = HashMap::new();
    if r15 {
        each(s, s.method(hrd, c"GetR15JointLabels", 1, |_| 0), |label| {
            fixed.insert(name(s, label), None);
        });
    }
    if character_rotation(s, humanoid).is_some() {
        s.set(frames, c"rotation");
    }
    s.truncate(rig);
    let joints = gather(s, objs, rig, frames, r15, &mut fixed);
    s.truncate(hrd);
    let mut used: HashSet<_> = fixed.values().flatten().copied().collect();
    let mut slots = LABELS.map(|(name, ..)| fixed.get(name).copied().flatten());
    let scores = scores(&joints);
    for pair in hand::order(s, scores.as_flattened(), |v| -*v) {
        let (j, i) = (pair / LABELS.len(), pair % LABELS.len());
        if scores[j][i] < 0.5 {
            break;
        }
        if slots[i].is_none() && used.insert(joints[j].id) {
            slots[i] = Some(joints[j].id);
        }
    }
    // Clear all slots before assigning so a joint can switch labels in one recording.
    for pass in [false, true] {
        for ((label, ..), id) in LABELS.into_iter().zip(slots) {
            if pass && id.is_none() {
                continue;
            }
            let key = rig_label(s, label);
            s.method(hrd, c"SetJoint", 0, |s| {
                s.dup(key);
                if let Some(id) = id.filter(|_| pass) {
                    instance_with(s, objs, id);
                } else {
                    unsafe { (api().pushnil)(s.0) };
                }
                2
            });
            s.truncate(hrd);
        }
    }
}
