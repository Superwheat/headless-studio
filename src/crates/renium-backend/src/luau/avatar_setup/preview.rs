//! ModelPreview. Reuse the detached viewport for pan, orbit and playback.
//! Applying a new description replaces the scene and invalidates pending loads.
use super::*;
use crate::luau::fitting::snapshot;
use renium_ipc::{AvatarScene, AvatarViewport};

fn dummy(s: S, scene: &AvatarScene, objs: c_int) -> c_int {
    let body = if let Some(id) = scene.avatar {
        let copy = s.method(instance_with(s, objs, id), c"Clone", 1, |_| 0);
        let origin = translation(s, [0.; 3]);
        s.method(copy, c"PivotTo", 0, |s| {
            s.dup(origin);
            1
        });
        copy
    } else {
        let model = new_instance(s, "Model");
        for &id in &scene.parts {
            let item = s.method(instance_with(s, objs, id), c"Clone", 1, |_| 0);
            let pos = vector(s, item, c"Position");
            push_with(
                s,
                0,
                &Value::Vector3(std::array::from_fn(|i| pos[i] - scene.origin[i])),
            );
            s.set(item, c"Position");
            parent(s, item, model);
            s.truncate(model);
        }
        model
    };
    s.str("Dummy");
    s.set(body, c"Name");
    each(s, s.method(body, c"GetDescendants", 1, |_| 0), |node| {
        if is_a(s, node, "LuaSourceContainer")
            || is_a(s, node, "Accessory")
            || (is_a(s, node, "Decal") && s.kind(by_class(s, node, "WrapTextureTransfer")) != T_NIL)
        {
            s.method(node, c"Destroy", 0, |_| 0);
        }
    });
    s.truncate(body);
    body
}

fn description(
    s: S,
    state: c_int,
    scene: &AvatarScene,
    objs: c_int,
    hum: c_int,
    skin: Option<[f32; 3]>,
) -> c_int {
    let desc = new_instance(s, "HumanoidDescription");
    for (from, to) in [
        ("BodyDepthScale", c"DepthScale"),
        ("BodyHeightScale", c"HeightScale"),
        ("BodyProportionScale", c"ProportionScale"),
        ("BodyWidthScale", c"WidthScale"),
        ("BodyTypeScale", c"BodyTypeScale"),
        ("HeadScale", c"HeadScale"),
    ] {
        let value = find(s, hum, from);
        if is_a(s, value, "NumberValue") {
            s.field(value, c"Value");
            s.set(desc, to);
        }
        s.truncate(desc);
    }
    let colors = by_class(s, s.field(state, c"dummy"), "BodyColors");
    for (from, to) in [
        (c"HeadColor3", c"HeadColor"),
        (c"TorsoColor3", c"TorsoColor"),
        (c"LeftArmColor3", c"LeftArmColor"),
        (c"RightArmColor3", c"RightArmColor"),
        (c"LeftLegColor3", c"LeftLegColor"),
        (c"RightLegColor3", c"RightLegColor"),
    ] {
        if let Some(c) = skin {
            push_with(s, 0, &Value::Color3(c));
        } else if s.kind(colors) != T_NIL {
            s.field(colors, from);
        } else {
            break;
        }
        s.set(desc, to);
        s.truncate(colors);
    }
    s.truncate(desc);
    let local_items = table(s);
    s.dup(local_items);
    s.set(state, c"local");
    let list = table(s);
    let mut count = 0;
    let mut local_count = 0;
    for (i, (slot, id, local)) in scene.equipment.iter().enumerate() {
        let order = (i + 1) as i64;
        match slot.as_str() {
            "FaceMakeup" | "EyeMakeup" | "LipMakeup" => {
                let decal = new_instance(s, "MakeupDescription");
                if *local {
                    s.method(instance_with(s, objs, *id), c"Clone", 1, |_| 0);
                    s.set(decal, c"Instance");
                } else {
                    s.int(*id as i64);
                    s.set(decal, c"AssetId");
                }
                let types = s.field(s.global(c"Enum"), c"MakeupType");
                s.field(
                    types,
                    match slot.as_str() {
                        "FaceMakeup" => c"Face",
                        "EyeMakeup" => c"Eye",
                        _ => c"Lip",
                    },
                );
                s.set(decal, c"MakeupType");
                s.int(order);
                s.set(decal, c"Order");
                parent(s, decal, desc);
            }
            _ if *local => {
                let item = publish::accessory(s, objs, *id, slot, false);
                let layer = by_class(s, find(s, item, "Handle"), "WrapLayer");
                if s.kind(layer) != T_NIL {
                    s.int(order);
                    s.set(layer, c"Order");
                }
                local_count += 1;
                s.int(local_count);
                s.dup(item);
                unsafe { (api().rawset)(s.0, local_items) };
            }
            "LeftGrip" | "RightGrip" => {
                s.int(*id as i64);
                with_cstr(slot, |key| s.set(state, key));
            }
            "Head" | "Torso" | "LeftArm" | "RightArm" | "LeftLeg" | "RightLeg"
            | "ClassicShirts" | "ClassicTShirts" | "ClassicPants" => {
                s.int(*id as i64);
                let name = match slot.as_str() {
                    "ClassicShirts" => "Shirt",
                    "ClassicTShirts" => "GraphicTShirt",
                    "ClassicPants" => "Pants",
                    _ => slot,
                };
                with_cstr(name, |key| s.set(desc, key));
            }
            _ => {
                count += 1;
                s.int(count);
                let row = table(s);
                s.int(*id as i64);
                s.set(row, c"AssetId");
                s.int(order);
                s.set(row, c"Order");
                let types = s.field(s.global(c"Enum"), c"AccessoryType");
                with_cstr(slot, |key| s.field(types, key));
                s.set(row, c"AccessoryType");
                s.truncate(row);
                unsafe { (api().rawset)(s.0, list) };
            }
        }
        s.truncate(list);
    }
    s.method(desc, c"SetAccessories", 0, |s| {
        s.dup(list);
        push_with(s, 0, &Value::Bool(true));
        2
    });
    desc
}

fn capture(s: S, state: c_int) {
    s.truncate(state);
    snapshot::capture::<true, false>(s, state, s.field(state, c"viewport"));
}

unsafe extern "C-unwind" fn dressed(l: L) -> c_int {
    let s = S(l);
    let request = s.number(1) as u64;
    let state = s.field(REGISTRY, VIEW);
    if s.kind(state) != T_TABLE || s.number(s.field(state, c"request")) as u64 != request {
        return 0;
    }
    let body = s.field(state, c"dummy");
    let hum = by_class(s, body, "Humanoid");
    if s.number(2) > 0. && unsafe { (api().toboolean)(l, 3) } != 0 {
        let gear = by_class(s, 4, "Accessory");
        if s.kind(gear) != T_NIL {
            parent(s, gear, body);
        }
    }
    for key in [c"LeftGrip", c"RightGrip"] {
        let id = s.field(state, key);
        if s.kind(id) != T_NIL {
            unsafe { (api().pushnil)(l) };
            s.set(state, key);
            service_call(
                s,
                request,
                s.int(1),
                s.service(c"InsertService"),
                c"LoadAsset",
                &[id],
                dressed,
            );
            return 0;
        }
    }
    let list = s.field(state, c"local");
    each(s, list, |item| {
        s.method(hum, c"AddAccessory", 0, |s| {
            s.dup(item);
            1
        });
    });
    capture(s, state);
    0
}

pub(in crate::luau) fn viewport(l: L, request: u64, view: Option<&AvatarViewport>) {
    if run(l, |t| {
        let s = S(t);
        let mut state = s.field(REGISTRY, VIEW);
        if view.is_none() || view.is_some_and(|v| v.scene.is_some()) {
            if s.kind(state) == T_TABLE {
                let screen = s.field(state, c"screen");
                if s.kind(screen) != T_NIL {
                    s.method(screen, c"Destroy", 0, |_| 0);
                }
                unsafe { (api().pushnil)(t) };
                s.set(REGISTRY, VIEW);
            }
            if view.is_none() {
                return;
            }
            s.truncate(0);
            state = table(s);
            s.dup(state);
            s.set(REGISTRY, VIEW);
        }
        let Some(view) = view else { return };
        s.int(request as i64);
        s.set(state, c"request");
        s.num(view.playhead.into());
        s.set(state, c"playhead");
        let [w, h] = view.size.map(i64::from);
        let vp = if view.scene.is_some() {
            let vp = snapshot::surface(s, w, h);
            s.dup(vp);
            s.set(state, c"viewport");
            s.field(vp, c"Parent");
            s.set(state, c"screen");
            let camera = new_instance(s, "Camera");
            parent(s, camera, vp);
            s.dup(camera);
            s.set(vp, c"CurrentCamera");
            vp
        } else {
            let vp = s.field(state, c"viewport");
            s.call_global(c"UDim2", c"fromOffset", 1, |s| {
                s.int(w);
                s.int(h);
                2
            });
            s.set(vp, c"Size");
            vp
        };
        let camera = s.field(vp, c"CurrentCamera");
        s.num(view.fov.into());
        s.set(camera, c"FieldOfView");
        push_with(s, 0, &Value::CFrame(view.camera));
        s.set(camera, c"CFrame");
        if let Some(scene) = &view.scene {
            s.truncate(state);
            let vp = s.field(state, c"viewport");
            let world = new_instance(s, "WorldModel");
            parent(s, world, vp);
            let base = named(s, "Part", "Platform");
            push_with(s, 0, &Value::Bool(true));
            s.set(base, c"Anchored");
            for (k, v) in [(c"Position", view.platform), (c"Size", [5., 0.2, 5.])] {
                push_with(s, 0, &Value::Vector3(v));
                s.set(base, k);
                s.truncate(base);
            }
            parent(s, base, world);
            s.truncate(world);
            let objs = s.field(REGISTRY, c"renium.objs");
            let body = dummy(s, scene, objs);
            parent(s, body, world);
            s.dup(body);
            s.set(state, c"dummy");
            s.int(scene.animation as i64);
            s.set(state, c"animation");
            if scene.avatar.is_some() && (!scene.equipment.is_empty() || view.skin.is_some()) {
                s.truncate(state);
                let objs = s.field(REGISTRY, c"renium.objs");
                let body = s.field(state, c"dummy");
                let hum = by_class(s, body, "Humanoid");
                let desc = description(s, state, scene, objs, hum, view.skin);
                s.truncate(desc);
                service_call(
                    s,
                    request,
                    s.int(0),
                    hum,
                    c"ApplyDescriptionAsync",
                    &[desc],
                    dressed,
                );
                return;
            }
        }
        capture(s, state);
    })
    .is_err()
        && view.is_some()
    {
        reply(request, Update::Preview([0; 2], Vec::new()));
    }
}
