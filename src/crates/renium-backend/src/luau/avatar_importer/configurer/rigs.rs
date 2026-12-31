//! RigFunctions.CreateImportedFbxModel and the three FixedRigPositions maps.
use super::*;
use crate::luau::avatar_preview::{translation, vector};

fn fixed_position(name: &str, scale: &str) -> Option<[f32; 3]> {
    let name = name.strip_suffix("Attachment")?;
    let (key, side) = if let Some(key) = name.strip_prefix("Left") {
        (key, -1.)
    } else if let Some(key) = name.strip_prefix("Right") {
        (key, 1.)
    } else {
        (name, 0.)
    };
    let i = match scale {
        "ProportionsNormal" => 1,
        "ProportionsSlender" => 2,
        _ => 0,
    };
    let hips = [0.5, 0.325, 0.31][i];
    let arms = [1.5, 1., 0.881][i];
    let shoulders = [1., 0.67, 0.587][i];
    let neck = [2., 1.807, 1.587][i];
    let body = [1., 0.983, 0.83][i];
    let front = [-0.5, -0.335, -0.294][i];
    let [x, y, z] = match key {
        "RootRig" | "WaistCenter" => [0.; 3],
        "WaistRig" => [0., [0.4, 0.488, 0.375][i], 0.],
        "NeckRig" | "Neck" => [0., neck, 0.],
        "ShoulderRig" => [shoulders, [1.763, 1.612, 1.408][i], 0.],
        "ElbowRig" => [arms, [1.035, 0.592, 0.49][i], 0.],
        "WristRig" => [arms, [0.275, -0.331, -0.341][i], 0.],
        "HipRig" => [hips, 0., 0.],
        "KneeRig" => [hips, [-0.822, -1.431, -1.332][i], 0.],
        "AnkleRig" => [hips, [-1.748, -3.031, -2.715][i], 0.],
        "Grip" => [arms, [0., -0.606, -0.616][i], 0.],
        "Shoulder" => [arms, [1.953, 1.877, 1.647][i], 0.],
        "BodyFront" => [0., body, front],
        "BodyBack" => [0., body, [0.5, 0.335, 0.293][i]],
        "Collar" => [shoulders, neck, 0.],
        "Foot" => [hips, [-2., -3.602, -3.084][i], 0.],
        "WaistFront" => [0., 0., front],
        "WaistBack" => [0., 0., -front],
        "FaceCenter" => [0., [2.5, 2.261, 2.042][i], 0.],
        "FaceFront" => [0., [2.5, 2.261, 2.042][i], [-0.6, -0.45, -0.428][i]],
        "Hair" | "Hat" => [0., [3.1, 2.807, 2.587][i], 0.],
        _ => return None,
    };
    ((x == 0.) == (side == 0.)).then_some([side * x, y, z])
}

fn fixed_rig(s: S, rig: c_int) -> c_int {
    let fixed = s.method(rig, c"Clone", 1, |_| 0);
    s.str("R15Fixed");
    s.set(fixed, c"Name");
    let root = s.field(fixed, c"HumanoidRootPart");
    let origin = vector(s, s.field(root, c"RootRigAttachment"), c"WorldPosition");
    s.truncate(fixed);
    let list = s.method(fixed, c"GetDescendants", 1, |_| 0);
    each(s, list, |item| {
        if is_a(s, item, "Motor6D") {
            s.method(item, c"Destroy", 0, |_| 0);
        }
    });
    each(s, list, |item| {
        if !is_a(s, item, "Attachment") {
            return;
        }
        let part = s.field(item, c"Parent");
        if s.text(s.field(part, c"Name")).as_deref() == Some("HumanoidRootPart") {
            return;
        }
        let scale = find(s, part, "AvatarPartScaleType");
        let scale = if s.kind(scale) == T_NIL {
            None
        } else {
            s.text(s.field(scale, c"Value"))
        };
        let name = s.text(s.field(item, c"Name")).unwrap();
        let Some(offset) = fixed_position(&name, scale.as_deref().unwrap_or_default()) else {
            return;
        };
        s.truncate(part);
        let old = find(s, item, "OriginalPosition");
        if s.kind(old) != T_NIL {
            s.method(old, c"Destroy", 0, |_| 0);
        }
        let point = push_with(
            s,
            0,
            &Value::Vector3([0, 1, 2].map(|i| origin[i] + offset[i])),
        );
        s.method(s.field(part, c"CFrame"), c"PointToObjectSpace", 1, |s| {
            s.dup(point);
            1
        });
        s.set(item, c"Position");
    });
    let humanoid = by_class(s, fixed, "Humanoid");
    if s.kind(humanoid) != T_NIL {
        s.field(s.field(s.global(c"Enum"), c"NameOcclusion"), c"NoOcclusion");
        s.set(humanoid, c"NameOcclusion");
        s.method(humanoid, c"BuildRigFromAttachments", 0, |_| 0);
    }
    s.truncate(fixed);
    fixed
}

fn joint_frame(s: S, joint: c_int, key: &CStr, [x, y]: [f64; 2], side: f64) {
    // Root and neck share a half turn about (0,1,1). Limb joints yaw ±90°.
    let q = std::f64::consts::FRAC_1_SQRT_2;
    let [qy, qz, qw] = if side == 0. {
        [q, q, 0.]
    } else {
        [side * q, 0., q]
    };
    s.call_global(c"CFrame", c"new", 1, |s| {
        for v in [x, y, 0., 0., qy, qz, qw] {
            s.num(v);
        }
        7
    });
    s.set(joint, key);
    s.truncate(joint);
}

fn r6(s: S) -> c_int {
    let model = named(s, "Model", "R6");
    for (name, joint, x, y, side) in [
        ("HumanoidRootPart", "", 0., 5.2, 0.),
        ("Torso", "Root Hip", 0., 5.2, 0.),
        ("Left Leg", "Left Hip", 0.5, 3.2, -1.),
        ("Right Leg", "Right Hip", -0.5, 3.2, 1.),
        ("Left Arm", "Left Shoulder", 1.5, 5.2, -1.),
        ("Right Arm", "Right Shoulder", -1.5, 5.2, 1.),
        ("Head", "Neck", 0., 6.7, 0.),
    ] {
        let part = named(s, "Part", name);
        let size = match name {
            "Head" => [2., 1., 1.],
            "Torso" | "HumanoidRootPart" => [2., 2., 1.],
            _ => [1., 2., 1.],
        };
        unsafe { (api().pushboolean)(s.0, i32::from(matches!(name, "Head" | "HumanoidRootPart"))) };
        s.set(part, c"CanCollide");
        push_with(s, 0, &Value::Vector3(size));
        s.set(part, c"Size");
        translation(s, [x, y, 4.5]);
        s.set(part, c"CFrame");
        let smooth = s.field(s.field(s.global(c"Enum"), c"SurfaceType"), c"Smooth");
        s.dup(smooth);
        s.set(part, c"TopSurface");
        s.set(part, c"BottomSurface");
        parent(s, part, model);
        s.truncate(part);
        if joint.is_empty() {
            s.num(1.);
            s.set(part, c"Transparency");
            s.dup(part);
            s.set(model, c"PrimaryPart");
        } else {
            let (origin, c0, c1) = match name {
                "Torso" => (c"HumanoidRootPart", [0.; 2], [0.; 2]),
                "Head" => (c"Torso", [0., 1.], [0., -0.5]),
                "Left Leg" | "Right Leg" => (c"Torso", [side, -1.], [side * 0.5, 1.]),
                _ => (c"Torso", [side, 0.5], [-side * 0.5, 0.5]),
            };
            let from = s.field(model, origin);
            let motor = named(s, "Motor6D", joint);
            s.dup(from);
            s.set(motor, c"Part0");
            s.dup(part);
            s.set(motor, c"Part1");
            joint_frame(s, motor, c"C0", c0, side);
            joint_frame(s, motor, c"C1", c1, side);
            s.num(0.1);
            s.set(motor, c"MaxVelocity");
            parent(s, motor, from);
        }
        if name == "Head" {
            s.truncate(part);
            let mesh = new_instance(s, "SpecialMesh");
            s.field(s.field(s.global(c"Enum"), c"MeshType"), c"Head");
            s.set(mesh, c"MeshType");
            push_with(s, 0, &Value::Vector3([1.25; 3]));
            s.set(mesh, c"Scale");
            parent(s, mesh, part);
            let decal = named(s, "Decal", "face");
            s.str("rbxasset://textures/face.png");
            s.set(decal, c"Texture");
            parent(s, decal, part);
        }
        s.truncate(model);
    }
    parent(s, new_instance(s, "Humanoid"), model);
    s.truncate(model);
    model
}

pub(in super::super) fn create(s: S, rig: c_int) -> c_int {
    let world = s.global(c"workspace");
    remove_named(s, world, "ImportedFbx");
    s.truncate(rig);
    let group = named(s, "Model", "ImportedFbx");
    s.str("R15ArtistIntent");
    s.set(rig, c"Name");
    parent(s, rig, group);
    for dx in [5., -5.] {
        let other = if dx > 0. { r6(s) } else { fixed_rig(s, rig) };
        let cf = s.field(s.field(rig, c"HumanoidRootPart"), c"CFrame");
        let root = s.field(other, c"HumanoidRootPart");
        let delta = translation(s, [dx, 0., 0.]);
        s.method(cf, c"ToWorldSpace", 1, |s| {
            s.dup(delta);
            1
        });
        s.set(root, c"CFrame");
        parent(s, other, group);
        s.truncate(group);
    }
    parent(s, group, s.global(c"workspace"));
    s.truncate(group);
    group
}
