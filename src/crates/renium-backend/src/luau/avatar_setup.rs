//! AvatarCompatibilityPreviewer AutoSetupContext. A single registry entry owns
//! the detached input and invalidates late service callbacks on close or cancel.
use super::avatar::*;
use super::avatar_preview::{translation, vector};
use super::*;
use base64::prelude::*;
use renium_ipc::{AvatarSetup, AvatarSetupUpdate as Update, Message};

pub(super) mod publish;

const STATE: &CStr = c"renium.avatarSetup";
const MAX_SERIALIZED: usize = 25_000_000;
pub(super) const VIEW: &CStr = c"renium.avatarViewport";

mod character;
mod output;
mod preview;
mod sizing;
pub(super) mod validation;
pub(super) use preview::viewport;

fn active(s: S, request: u64) -> Option<c_int> {
    let state = s.field(REGISTRY, STATE);
    (s.kind(state) == T_TABLE && s.number(s.field(state, c"request")) as u64 == request)
        .then_some(state)
}

fn clear(s: S) {
    unsafe { (api().pushnil)(s.0) };
    s.set(REGISTRY, STATE);
}

fn reply(request: u64, update: Update) {
    send(request, Message::AutoSetupState(update));
}

fn table(s: S) -> c_int {
    unsafe { (api().createtable)(s.0, 0, 0) };
    s.top()
}

fn creator(s: S) -> c_int {
    let data = table(s);
    let game = s.global(c"game");
    let group = name(s, s.field(game, c"CreatorType")) == "Group"
        && s.number(s.field(game, c"CreatorId")) > 0.;
    if group {
        s.field(game, c"CreatorId");
    } else {
        s.method(s.service(c"StudioService"), c"GetUserId", 1, |_| 0);
    }
    s.set(data, c"CreatorId");
    let kinds = s.field(s.global(c"Enum"), c"AssetCreatorType");
    s.field(kinds, if group { c"Group" } else { c"User" });
    s.set(data, c"CreatorType");
    s.truncate(data);
    data
}

fn prepare(s: S, state: c_int, input: &AvatarSetup) -> c_int {
    let model = named(s, "Model", &input.name);
    let saved = new_instance(s, "Folder");
    s.dup(saved);
    s.set(state, c"accessories");
    let frames = table(s);
    s.dup(frames);
    s.set(state, c"pieceFrames");
    let objs = s.field(REGISTRY, c"renium.objs");
    for (id, label) in &input.roots {
        let copy = s.method(instance_with(s, objs, *id), c"Clone", 1, |_| 0);
        if s.kind(copy) == T_NIL {
            raise(s, "Failed to clone body");
        }
        let original = name(s, copy);
        if original == *label
            && is_a(s, copy, "Model")
            && s.kind(by_class(s, copy, "Humanoid")) != T_NIL
        {
            s.method(copy, c"Clone", 1, |_| 0);
            s.set(state, c"reference");
        } else if is_a(s, copy, "BasePart") || is_a(s, copy, "Model") {
            s.str(&original);
            if is_a(s, copy, "Model") {
                s.method(copy, c"GetBoundingBox", 1, |_| 0);
            } else {
                s.field(copy, c"CFrame");
            }
            unsafe { (api().rawset)(s.0, frames) };
        }
        s.str(label);
        s.set(copy, c"Name");
        parent(s, copy, model);
        s.truncate(objs);
    }
    each(s, s.method(model, c"GetChildren", 1, |_| 0), |node| {
        if is_a(s, node, "Folder") {
            each(s, s.method(node, c"GetChildren", 1, |_| 0), |item| {
                parent(s, item, model)
            });
            s.method(node, c"Destroy", 0, |_| 0);
        }
    });
    let parts = s.method(model, c"GetDescendants", 1, |_| 0);
    each(s, parts, |item| {
        if is_a(s, item, "Accessory") {
            parent(s, item, saved);
        } else if is_a(s, item, "LuaSourceContainer") {
            s.method(item, c"Destroy", 0, |_| 0);
        } else {
            each(s, s.method(item, c"GetTags", 1, |_| 0), |tag| {
                s.method(item, c"RemoveTag", 0, |s| {
                    s.dup(tag);
                    1
                });
            });
        }
    });
    // Serialize a centered copy. Gather all transforms before changing welded parts.
    let size = s.method(model, c"GetBoundingBox", 2, |_| 0);
    // getTargetBoundingBox uses the original selection, even after the
    // serialized body has been centered and nested in a temporary Model.
    let target = if let [(id, _)] = input.roots.as_slice() {
        instance_with(s, objs, *id)
    } else {
        model
    };
    if is_a(s, target, "BasePart") {
        s.field(target, c"CFrame");
        s.field(target, c"Size");
    } else if target != model && is_a(s, target, "Model") {
        s.method(target, c"GetBoundingBox", 2, |_| 0);
    } else {
        s.dup(size - 1);
        s.dup(size);
    }
    s.set(state, c"size");
    s.set(state, c"origin");
    s.truncate(size);
    let center = translation(s, vector(s, size - 1, c"Position"));
    let frames = table(s);
    each(s, s.method(model, c"GetDescendants", 1, |_| 0), |part| {
        if is_a(s, part, "BasePart") {
            s.dup(part);
            s.method(center, c"ToObjectSpace", 1, |s| {
                s.field(part, c"CFrame");
                1
            });
            unsafe { (api().rawset)(s.0, frames) };
        }
    });
    s.truncate(frames);
    unsafe { (api().pushnil)(s.0) };
    while unsafe { (api().next)(s.0, frames) } != 0 {
        s.set(frames + 1, c"CFrame");
    }
    s.truncate(model);
    character::identify(s, state, model);
    model
}

fn serialize(s: S, model: c_int) -> c_int {
    let instances = table(s);
    s.int(1);
    s.dup(model);
    unsafe { (api().rawset)(s.0, instances) };
    s.method(
        s.service(c"StudioAssetService"),
        c"SerializeInstances",
        1,
        |s| {
            s.dup(instances);
            1
        },
    )
}

fn start(s: S, request: u64, input: &AvatarSetup) {
    if crate::fs::isolate_dir().is_some() {
        raise(s, "Avatar Setup is unavailable in isolated sessions");
    }
    let state = table(s);
    s.int(request as i64);
    s.set(state, c"request");
    s.str(&input.name);
    s.set(state, c"name");
    s.method(s.service(c"HttpService"), c"JSONDecode", 1, |s| {
        s.str(&input.settings);
        1
    });
    s.set(state, c"settings");
    s.truncate(state);
    let model = prepare(s, state, input);
    s.dup(state);
    s.set(REGISTRY, STATE);
    if character::reuse(s, state, request) {
        return;
    }
    let data = serialize(s, model);
    let raw = bytes(s, data);
    let inline = raw.len().div_ceil(3) * 4 <= MAX_SERIALIZED;
    if inline {
        s.str(&BASE64_STANDARD.encode(raw));
    } else {
        s.dup(data);
    }
    s.set(state, c"payload");
    s.truncate(state);
    if inline {
        s.str("no model uploaded");
        s.set(state, c"asset");
        submit(s, request, state, true);
    } else {
        let options = creator(s);
        for (key, value) in [
            (c"AssetType", "Model"),
            (c"AssetName", "Auto-setup character model"),
            (c"Description", "Auto-setup character model"),
            (c"ContentType", "model/x-rbxm"),
            (c"Token", ""),
        ] {
            s.str(value);
            s.set(options, key);
        }
        s.int(0);
        s.set(options, c"AssetId");
        let extra = table(s);
        unsafe { (api().pushboolean)(s.0, 0) };
        s.set(extra, c"PublishAsPackage");
        s.set(options, c"AdditionalParameters");
        service_call(
            s,
            request,
            state,
            s.service(c"PublishService"),
            c"CreateAssetOrAssetVersionAndPollAssetWithTelemetryAsyncWithAddParam",
            &[s.field(state, c"payload"), options],
            uploaded,
        );
    }
}

fn callback(s: S, request: u64, function: CFn) -> c_int {
    s.int(request as i64);
    unsafe { (api().pushcclosurek)(s.0, function, c"autoSetup".as_ptr(), 1, std::ptr::null()) };
    s.top()
}

fn submit(s: S, request: u64, state: c_int, inline: bool) {
    s.truncate(state);
    let service = s.service(c"StudioAssetService");
    let method = if inline {
        c"AutoSetupSerializedAvatarAsync"
    } else {
        c"AutoSetupAvatarAsync"
    };
    service_call_with(
        s,
        request,
        state,
        service,
        method,
        |s| {
            s.field(state, c"payload");
            unsafe { (api().pushnil)(s.0) };
            s.set(state, c"payload");
            if inline {
                creator(s);
                let meta = table(s);
                s.field(state, c"hash");
                s.set(meta, c"AssetDataHash");
            }
            callback(s, request, progress);
            callback(s, request, metadata);
            s.field(state, c"settings");
            if inline { 6 } else { 4 }
        },
        finished,
    );
}

unsafe extern "C-unwind" fn uploaded(l: L) -> c_int {
    let s = S(l);
    let request = s.number(1) as u64;
    if active(s, request).is_none() {
        return 0;
    }
    if unsafe { (api().toboolean)(l, 3) } == 0 {
        clear(s);
        reply(request, Update::Failed(s.text(4).unwrap_or_default()));
    } else {
        let id = s.number(s.field(4, c"AssetId")) as u64;
        s.str(&format!("rbxassetid://{id}"));
        s.dup(s.top());
        s.set(2, c"asset");
        s.set(2, c"payload");
        submit(s, request, 2, false);
    }
    0
}

unsafe extern "C-unwind" fn metadata(l: L) -> c_int {
    let s = S(l);
    if let Some(state) = active(s, s.number(GLOBALS - 1) as u64)
        && bytes(s, s.field(1, c"notificationType")) == b"AutoSetupJobInitialization"
        && !bytes(s, s.field(1, c"jobId")).is_empty()
    {
        s.set(state, c"jobId");
    }
    0
}

unsafe extern "C-unwind" fn progress(l: L) -> c_int {
    let s = S(l);
    let request = s.number(GLOBALS - 1) as u64;
    let Some(state) = active(s, request) else {
        return 0;
    };
    let rank = match bytes(s, s.field(1, c"jobStatus")) {
        b"Created" => 1,
        b"Pending" => 2,
        b"Processing" => 3,
        b"Finalizing" => 4,
        b"Completed" => 5,
        b"Invalid" => 101,
        b"Failed" => 102,
        b"Canceled" => 103,
        _ => return 0,
    };
    if rank != 1
        && (bytes(s, s.field(1, c"jobId")) != bytes(s, s.field(state, c"jobId"))
            || s.number(s.field(state, c"rank")) > rank as f64)
    {
        return 0;
    }
    s.int(rank);
    s.set(state, c"rank");
    let [start, end, done] = [c"completionStart", c"completionEnd", c"progressPercentage"]
        .map(|k| s.number(s.field(1, k)));
    let name = s.text(s.field(1, c"progressName")).unwrap_or_default();
    reply(
        request,
        Update::Progress(name, (start + (end - start) * done) as f32),
    );
    0
}

// getRotationInXZPlane and BoundingBoxUtils.axisAlignedBoxSize. The lateral
// spacing uses the projected width, while the vertical offset uses the AABB.
fn upright(s: S, frame: c_int, dims: [f32; 3]) -> ([f32; 12], f32, f32) {
    let mut cf = read_cframe(s, frame);
    let extent = |i: usize| {
        (0..3)
            .map(|j| (cf[3 + 3 * i + j] * dims[j]).abs())
            .sum::<f32>()
    };
    let [x, y, z] = [0, 1, 2].map(extent);
    let len = cf[5].hypot(cf[11]);
    if len > 0. {
        let (a, b) = (cf[5] / len, cf[11] / len);
        cf[3..].copy_from_slice(&[b, 0., a, 0., 1., 0., -a, 0., b]);
    }
    (cf, cf[3] * x + cf[4] * y + cf[5] * z, y)
}

fn query_params(s: S, world: c_int, model: c_int, class: &CStr) -> c_int {
    let params = s.call_global(class, c"new", 1, |_| 0);
    let excluded = table(s);
    s.int(1);
    s.dup(model);
    unsafe { (api().rawset)(s.0, excluded) };
    s.int(2);
    s.field(world, c"CurrentCamera");
    unsafe { (api().rawset)(s.0, excluded) };
    s.set(params, c"FilterDescendantsInstances");
    s.field(s.field(s.global(c"Enum"), c"RaycastFilterType"), c"Exclude");
    s.set(params, c"FilterType");
    s.truncate(params);
    params
}

// AutoSetupUtils #11, #13-18. Cast with the full returned box, test overlap
// with its 75% inset, and retain the actual primary-to-box transform.
fn place(s: S, state: c_int, model: c_int) {
    let size = s.method(model, c"GetBoundingBox", 2, |_| 0);
    let dims = read_vec3(s, size, [c"X", c"Y", c"Z"]);
    let (_, width, height) = upright(s, size - 1, dims);
    let primary = s.field(model, c"PrimaryPart");
    let relative = s.method(size - 1, c"ToObjectSpace", 1, |s| {
        s.field(primary, c"CFrame");
        1
    });
    let down = translation(s, [0., -dims[1] * 0.5, 0.]);
    let bottom = s.method(size - 1, c"ToWorldSpace", 1, |s| {
        s.dup(down);
        1
    });
    s.method(s.field(primary, c"CFrame"), c"ToObjectSpace", 1, |s| {
        s.dup(bottom);
        1
    });
    s.set(primary, c"PivotOffset");
    s.truncate(relative);
    let (origin, w, h) = upright(s, s.field(state, c"origin"), vector(s, state, c"size"));
    s.truncate(relative);
    let base = push_with(s, 0, &Value::CFrame(origin));
    let world = s.global(c"workspace");
    let overlap = query_params(s, world, model, c"OverlapParams");
    push_with(s, 0, &Value::Bool(true));
    s.set(overlap, c"RespectCanCollide");
    s.int(1);
    s.set(overlap, c"MaxParts");
    let ray = query_params(s, world, model, c"RaycastParams");
    push_with(s, 0, &Value::Bool(false));
    s.set(ray, c"IgnoreWater");
    let extent = push_with(s, 0, &Value::Vector3(dims.map(|d| d * 0.75)));
    let depth = (height * 0.5).clamp(1., 512.);
    let direction = push_with(s, 0, &Value::Vector3([0., -depth, 0.]));
    for (attempt, i) in (1..=10).flat_map(|i| [i, -i]).chain([1]).enumerate() {
        s.truncate(direction);
        let dx = (w + width) * 0.5 + (width + 2.) * (i - 1) as f32;
        let delta = translation(s, [-dx, (height - h) * 0.5, 0.]);
        let mut frame = s.method(base, c"ToWorldSpace", 1, |s| {
            s.dup(delta);
            1
        });
        let mut cast = read_cframe(s, frame);
        cast[1] += depth * 0.5;
        let cast_cf = push_with(s, 0, &Value::CFrame(cast));
        let hit = s.method(world, c"Blockcast", 1, |s| {
            for index in [cast_cf, size, direction, ray] {
                s.dup(index);
            }
            4
        });
        if s.kind(hit) != T_NIL {
            let y = vector(s, hit, c"Position")[1] + dims[1] * 0.5;
            frame = translation(s, [cast[0], y, cast[2]]);
        }
        s.truncate(frame);
        if attempt < 20 {
            let parts = s.method(world, c"GetPartBoundsInBox", 1, |s| {
                s.dup(frame);
                s.dup(extent);
                s.dup(overlap);
                3
            });
            if unsafe { (api().objlen)(s.0, parts) } != 0 {
                continue;
            }
        }
        let pivot = s.method(frame, c"ToWorldSpace", 1, |s| {
            s.dup(relative);
            1
        });
        s.method(model, c"SetPrimaryPartCFrame", 0, |s| {
            s.dup(pivot);
            1
        });
        break;
    }
}

fn end_recording(s: S, state: c_int, op: &CStr) {
    let token = s.field(state, c"recording");
    if s.kind(token) != T_NIL {
        unsafe { (api().pushnil)(s.0) };
        s.set(state, c"recording");
        let ops = s.field(s.global(c"Enum"), c"FinishRecordingOperation");
        s.method(
            s.service(c"ChangeHistoryService"),
            c"FinishRecording",
            0,
            |s| {
                s.dup(token);
                s.field(ops, op);
                2
            },
        );
    }
}

fn insert(s: S, state: c_int, result: c_int) {
    s.truncate(result);
    let model = s.method(result, c"Clone", 1, |_| 0);
    if s.kind(s.field(model, c"PrimaryPart")) == T_NIL {
        let primary = s.method(model, c"FindFirstChildWhichIsA", 1, |s| {
            s.str("BasePart");
            1
        });
        if s.kind(primary) == T_NIL {
            raise(s, "Auto setup returned model with no primary part");
        }
        s.set(model, c"PrimaryPart");
    }
    let mut name = s.text(s.field(state, c"name")).unwrap_or_default();
    if name.to_ascii_lowercase().ends_with("_geo") {
        name.truncate(name.len() - 4);
    }
    s.str(&format!("{name}_autosetup"));
    s.set(model, c"Name");
    let settings = s.field(state, c"settings");
    let platform = bytes(s, s.field(settings, c"SetupType")) == b"Platform"
        && unsafe { (api().toboolean)(s.0, s.field(settings, c"ClothingOnly")) } == 0;
    for attr in [
        "RBX_AutoSetupped",
        "RBX_AutoSetupInputAsset",
        "RBX_AutoSetupOriginalModelHash",
        "RBX_ImportMethod",
        "RBX_AvatarPreviewer_Platform",
    ] {
        if attr.ends_with("_Platform") && !platform {
            continue;
        }
        s.method(model, c"SetAttribute", 0, |s| {
            s.str(attr);
            match attr {
                "RBX_AutoSetupInputAsset" => s.field(state, c"asset"),
                "RBX_AutoSetupOriginalModelHash" => s.field(state, c"hash"),
                "RBX_ImportMethod" => s.int(0),
                _ => push_with(s, 0, &Value::Bool(true)),
            };
            2
        });
    }
    let reference = s.kind(s.field(state, c"reference")) != T_NIL;
    let plus = !reference && unsafe { (api().toboolean)(s.0, s.field(settings, c"R15Plus")) } != 0;
    s.truncate(model);
    output::finish(s, state, model);
    s.truncate(model);
    if !reference {
        place(s, state, model);
    }
    s.truncate(model);
    let history = s.service(c"ChangeHistoryService");
    reset_first_recording(s, history);
    s.method(history, c"TryBeginRecording", 1, |s| {
        s.str("AvatarAutoSetup");
        s.str("Avatar Auto Setup");
        2
    });
    s.set(state, c"recording");
    parent(s, model, s.global(c"workspace"));
    if plus {
        adaptive_animation::auto_all(
            s,
            model,
            emulation::flag(s.0, c"GetFastFlag", "AvatarPreviewerCreateDRDs"),
        );
    }
    set_selection(s, s.field(REGISTRY, c"renium.objs"), &[id_of(s, model)]);
    s.truncate(model);
    end_recording(s, state, c"Commit");
}

unsafe extern "C-unwind" fn finished(l: L) -> c_int {
    let s = S(l);
    let request = s.number(1) as u64;
    if active(s, request).is_none() {
        return 0;
    }
    let update = if unsafe { (api().toboolean)(l, 3) } == 0 {
        end_recording(s, 2, c"Cancel");
        Update::Failed(s.text(4).unwrap_or_default())
    } else {
        let Some(model) = output::assemble(s, request) else {
            return 0;
        };
        let settings = s.field(2, c"settings");
        if (!emulation::flag(
            s.0,
            c"GetFastFlag",
            "AvatarPreviewerAutoValidatePlatformOnly",
        ) || bytes(s, s.field(settings, c"SetupType")) != b"Development")
            && s.kind(s.field(2, c"reference")) == T_NIL
        {
            s.dup(model);
            s.set(2, c"sizedBody");
            sizing::measure(s, request, 0);
            return 0;
        }
        insert(s, 2, model);
        Update::Inserted
    };
    clear(s);
    reply(request, update);
    0
}

unsafe extern "C-unwind" fn cancelled(_: L) -> c_int {
    0
}

fn cancel(s: S, request: u64) {
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) != T_TABLE {
        return;
    }
    clear(s);
    let id = s.field(state, c"jobId");
    if !bytes(s, id).is_empty() {
        service_call(
            s,
            request,
            id,
            s.service(c"StudioAssetService"),
            c"CancelAutoSetupAvatarAsync",
            &[id],
            cancelled,
        );
    }
}

pub(super) fn handle(l: L, request: u64, input: Option<&AvatarSetup>) {
    if let Err(error) = run(l, |t| {
        let s = S(t);
        cancel(s, request);
        if let Some(input) = input {
            s.truncate(0);
            start(s, request, input);
        } else {
            unsafe { (api().pushnil)(s.0) };
            s.set(REGISTRY, character::CACHE);
            unsafe { (api().pushnil)(s.0) };
            s.set(REGISTRY, validation::CACHE);
        }
    }) {
        clear(S(l));
        reply(request, Update::Failed(error));
    }
}
