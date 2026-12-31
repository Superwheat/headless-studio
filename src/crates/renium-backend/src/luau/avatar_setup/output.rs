//! AutoSetupUtils #3, #20-33, #37-47. Build the result off-tree, then commit once.
use super::*;
use renium_ipc::AVATAR_R15_PARTS as LIMBS;

fn flag(s: S, name: &str) -> bool {
    emulation::flag(s.0, c"GetFastFlag", name)
}

fn mannequin(s: S, desc: c_int) {
    for (key, id) in [
        (c"Head", 72510165520892),
        (c"Torso", 116488623753864),
        (c"LeftArm", 133986177057036),
        (c"RightArm", 101158810738872),
        (c"LeftLeg", 78536356632840),
        (c"RightLeg", 129290873866258),
    ] {
        s.int(id);
        s.set(desc, key);
    }
    let gray = push_with(s, 0, &Value::Color3([0.5; 3]));
    for key in [
        c"HeadColor",
        c"TorsoColor",
        c"LeftArmColor",
        c"RightArmColor",
        c"LeftLegColor",
        c"RightLegColor",
    ] {
        s.dup(gray);
        s.set(desc, key);
    }
    for key in [
        c"ClimbAnimation",
        c"FallAnimation",
        c"IdleAnimation",
        c"JumpAnimation",
        c"MoodAnimation",
        c"RunAnimation",
        c"SwimAnimation",
        c"WalkAnimation",
    ] {
        s.int(0);
        s.set(desc, key);
    }
}

fn animations(s: S, rig: c_int, body: c_int) {
    let script = find(s, rig, "Animate");
    if s.kind(script) == T_NIL {
        return;
    }
    // The shipped script intentionally uses the fall clip for Swim as well.
    for (group, clip, id) in [
        ("walk", "WalkAnim", 16562332340u64),
        ("run", "RunAnim", 16562326358),
        ("idle", "Animation1", 16562317918),
        ("jump", "JumpAnim", 16562321958),
        ("climb", "ClimbAnim", 16562307212),
        ("fall", "FallAnim", 16562311455),
        ("swim", "Swim", 16562311455),
    ] {
        let folder = find(s, script, group);
        if s.kind(folder) != T_NIL {
            let item = find(s, folder, clip);
            if is_a(s, item, "Animation") {
                s.str(&format!("rbxassetid://{id}"));
                s.set(item, c"AnimationId");
            }
        }
        s.truncate(script);
    }
    s.str("AnimateScript");
    s.set(script, c"Name");
    parent(s, script, body);
}

// The same job owns the service result, optional template outfit and R15 dummy.
// Each yielding step re-enters finished(), so a cancelled job cannot insert.
pub(super) fn assemble(s: S, request: u64) -> Option<c_int> {
    let state = 2;
    let settings = s.field(state, c"settings");
    let template =
        unsafe { (api().toboolean)(s.0, s.field(settings, c"shouldCreateTemplateBody")) } != 0;
    let pending = s.field(state, c"result");
    if s.kind(pending) == T_NIL {
        reply(request, Update::Progress("InsertingResults".into(), 0.95));
        character::remember(s, state, 4);
        s.dup(4);
        s.set(state, c"result");
        if template {
            service_call(
                s,
                request,
                state,
                s.service(c"Players"),
                c"GetHumanoidDescriptionFromOutfitIdAsync",
                &[s.int(12006493372)],
                finished,
            );
            return None;
        }
    }
    let reference = s.field(state, c"reference");
    let reference_only = s.kind(reference) != T_NIL;
    if !reference_only && (s.kind(pending) == T_NIL || is_a(s, 4, "HumanoidDescription")) {
        let desc = if template {
            mannequin(s, 4);
            4
        } else {
            new_instance(s, "HumanoidDescription")
        };
        let rig = s.field(s.field(s.global(c"Enum"), c"HumanoidRigType"), c"R15");
        let verify = s.field(
            s.field(s.global(c"Enum"), c"AssetTypeVerification"),
            c"ClientOnly",
        );
        let args = [desc, rig, verify];
        service_call(
            s,
            request,
            state,
            s.service(c"Players"),
            c"CreateHumanoidModelFromDescriptionAsync",
            &args[..if template { 2 } else { 3 }],
            finished,
        );
        return None;
    }
    let body = if template {
        each(s, s.method(4, c"GetDescendants", 1, |_| 0), |part| {
            if is_a(s, part, "BasePart") {
                push_with(s, 0, &Value::Bool(false));
                s.set(part, c"Locked");
            } else if is_a(s, part, "Accessory") || is_a(s, part, "Shirt") || is_a(s, part, "Pants")
            {
                s.method(part, c"Destroy", 0, |_| 0);
            }
        });
        let origin = translation(s, [0.; 3]);
        s.method(4, c"PivotTo", 0, |s| {
            s.dup(origin);
            1
        });
        4
    } else if reference_only {
        reference
    } else {
        pending
    };
    if body != pending {
        let result = s.field(state, c"result");
        let frames = s.field(state, c"pieceFrames");
        each(s, s.method(result, c"GetDescendants", 1, |_| 0), |part| {
            if !is_a(s, part, "BasePart") {
                return;
            }
            let label = name(s, part);
            if label != "RootPart" && !LIMBS.contains(&label.as_str()) {
                if reference_only {
                    s.str(clean_name(&label).unwrap_or(&label));
                    unsafe { (api().rawget)(s.0, frames) };
                    if s.kind(-1) != T_NIL {
                        s.set(part, c"CFrame");
                    }
                }
                parent(s, part, body);
            }
        });
    }
    if !template && body == pending {
        animations(s, 4, body);
    }
    Some(body)
}

fn appearance(s: S, model: c_int) {
    let clear = flag(s, "AvatarPreviewerClearTextureIdWithSurfaceAppearance");
    let overlay = flag(s, "AvatarPreviewerForceBodyPartOverlayAlphaMode");
    each(s, s.method(model, c"GetDescendants", 1, |_| 0), |part| {
        if !is_a(s, part, "MeshPart") {
            return;
        }
        let surface = by_class(s, part, "SurfaceAppearance");
        let texture = s.field(part, c"TextureID");
        if s.kind(surface) != T_NIL {
            if overlay && LIMBS.contains(&name(s, part).as_str()) {
                s.field(s.field(s.global(c"Enum"), c"AlphaMode"), c"Overlay");
                s.set(surface, c"AlphaMode");
            }
        } else if !bytes(s, texture).is_empty() {
            let new = new_instance(s, "SurfaceAppearance");
            s.dup(texture);
            s.set(new, c"ColorMap");
            parent(s, new, part);
        }
        if clear && !bytes(s, texture).is_empty() {
            s.str("");
            s.set(part, c"TextureID");
        }
    });
    if s.kind(by_class(s, model, "BodyColors")) == T_NIL {
        let colors = new_instance(s, "BodyColors");
        for (limb, key) in [
            ("Head", c"HeadColor3"),
            ("UpperTorso", c"TorsoColor3"),
            ("LeftUpperArm", c"LeftArmColor3"),
            ("RightUpperArm", c"RightArmColor3"),
            ("LeftUpperLeg", c"LeftLegColor3"),
            ("RightUpperLeg", c"RightLegColor3"),
        ] {
            let part = find(s, model, limb);
            if is_a(s, part, "BasePart") {
                s.field(part, c"Color");
                s.set(colors, key);
            }
            s.truncate(colors);
        }
        parent(s, colors, model);
    }
}

fn translate(s: S, model: c_int) {
    let torso = find(s, model, "LowerTorso");
    if !is_a(s, torso, "BasePart") {
        return;
    }
    let joint = find(s, torso, "Root");
    if !is_a(s, joint, "Motor6D") {
        return;
    }
    let base = s.field(joint, c"Part0");
    if s.kind(base) == T_NIL {
        return;
    }
    let frame = s.method(s.field(base, c"CFrame"), c"ToWorldSpace", 1, |s| {
        s.field(joint, c"C0");
        1
    });
    let inverse = s.method(s.field(joint, c"C1"), c"Inverse", 1, |_| 0);
    let aligned = s.method(frame, c"ToWorldSpace", 1, |s| {
        s.dup(inverse);
        1
    });
    let from = vector(s, torso, c"Position");
    let to = vector(s, aligned, c"Position");
    for limb in LIMBS {
        s.truncate(model);
        let part = find(s, model, limb);
        if is_a(s, part, "BasePart") {
            let p = vector(s, part, c"Position");
            push_with(
                s,
                0,
                &Value::Vector3(std::array::from_fn(|i| p[i] + to[i] - from[i])),
            );
            s.set(part, c"Position");
        }
    }
}

fn clean_name(label: &str) -> Option<&str> {
    ["RBX_EYE_LC_", "RBX_LC_", "RBX_RIGID_"]
        .iter()
        .find_map(|p| label.strip_prefix(*p))
}

fn rigid(s: S, model: c_int, part: c_int) {
    let att = s.method(part, c"FindFirstChildWhichIsA", 1, |s| {
        s.str("Attachment");
        1
    });
    if s.kind(att) == T_NIL {
        return;
    }
    let key = name(s, att);
    for limb in LIMBS {
        s.truncate(att);
        let target = find(s, model, limb);
        if s.kind(target) == T_NIL {
            continue;
        }
        let anchor = find(s, target, &key);
        if !is_a(s, anchor, "Attachment") {
            continue;
        }
        let local = s.method(s.field(part, c"CFrame"), c"ToObjectSpace", 1, |s| {
            s.field(att, c"WorldCFrame");
            1
        });
        let inverse = s.method(local, c"Inverse", 1, |_| 0);
        s.method(s.field(anchor, c"WorldCFrame"), c"ToWorldSpace", 1, |s| {
            s.dup(inverse);
            1
        });
        s.set(part, c"CFrame");
        break;
    }
}

fn clothing(s: S, model: c_int) {
    let mut layers = Vec::new();
    let list = s.method(model, c"GetChildren", 1, |_| 0);
    let mut index = 0;
    each(s, list, |part| {
        index += 1;
        if !is_a(s, part, "BasePart") {
            return;
        }
        let label = name(s, part);
        if label.starts_with("RBX_RIGID_") {
            rigid(s, model, part);
            s.truncate(part);
        }
        if label.contains("_Att") {
            s.method(part, c"Destroy", 0, |_| 0);
            return;
        }
        if !is_a(s, part, "MeshPart") {
            return;
        }
        let layer = by_class(s, part, "WrapLayer");
        let eye = label.starts_with("RBX_EYE_LC_");
        if s.kind(layer) != T_NIL {
            let modes = s.field(s.global(c"Enum"), c"WrapLayerAutoSkin");
            s.field(
                modes,
                if eye {
                    c"EnabledOverride"
                } else {
                    c"EnabledPreserve"
                },
            );
            s.set(layer, c"AutoSkin");
            layers.push((vector(s, part, c"Size").into_iter().product::<f32>(), index));
        }
        if let Some(clean) = clean_name(&label) {
            s.str(clean);
            s.set(part, c"Name");
            s.method(part, c"SetAttribute", 0, |s| {
                s.str("RBX_AutoSetupped");
                push_with(s, 0, &Value::Bool(true));
                2
            });
        }
    });
    layers.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (i, (_, index)) in layers.into_iter().enumerate() {
        s.truncate(list);
        unsafe { (api().rawgeti)(s.0, list, index) };
        let layer = by_class(s, s.top(), "WrapLayer");
        s.int(i as i64 + 1);
        s.set(layer, c"Order");
    }
}

pub(super) fn finish(s: S, state: c_int, model: c_int) {
    let size = sizing::compute(s, state, model);
    s.truncate(model);
    translate(s, model);
    s.truncate(model);
    clothing(s, model);
    s.truncate(model);
    if let Some(size) = size {
        sizing::apply(s, model, size);
        s.truncate(model);
    }
    let hum = by_class(s, model, "Humanoid");
    if s.kind(hum) != T_NIL && s.kind(s.field(state, c"reference")) == T_NIL {
        let saved = s.field(state, c"accessories");
        each(s, s.method(saved, c"GetChildren", 1, |_| 0), |item| {
            s.method(hum, c"AddAccessory", 0, |s| {
                s.dup(item);
                1
            });
        });
    }
    s.truncate(model);
    appearance(s, model);
}
