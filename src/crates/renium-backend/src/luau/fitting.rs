//! Accessory fitting. The registry owns only this editor's preview, never a
//! workspace item found by name. Closing during LoadLocalAsset invalidates it.
use super::avatar::*;
use super::avatar_preview::{look_at, translation, vector};
use super::*;
use renium_ipc::{AccessoryFit as Action, AccessoryFitUpdate as Update, Message};

mod bundle;
mod cage;
mod controls;
mod layers;
mod legacy;
mod picker;
mod preview;
pub(super) mod snapshot;
mod wire;

const STATE: &CStr = c"renium.fitting";
const MANNEQUIN: &str = "rbxasset://models/LayeredClothingEditor/mannequin.rbxm";

// Unlike Job::Lua, the native preview has no SERVING entry. Its yielding
// callbacks need Edit steps even when the camera and the shell are idle.
static FIRST_FRAME_UNTIL: AtomicU64 = AtomicU64::new(0);

pub(super) fn first_frame_pending() -> bool {
    let until = FIRST_FRAME_UNTIL.load(Relaxed);
    until != 0 && crate::frame::clock() < until
}

fn release(s: S) {
    FIRST_FRAME_UNTIL.store(0, Relaxed);
    let base = s.top();
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) == T_TABLE {
        emulation::disconnect(s, &[picker::CONNECTION]);
        unsafe { (api().pushnil)(s.0) };
        s.set(REGISTRY, STATE);
        let viewport = s.field(state, c"viewport");
        if s.kind(viewport) != T_NIL {
            s.method(s.field(viewport, c"Parent"), c"Destroy", 0, |_| 0);
        }
        snapshot::close_thumbnail(s);
        for key in [c"box", c"model", c"pending", c"body"] {
            let item = s.field(state, key);
            if s.kind(item) != T_NIL {
                s.method(item, c"Destroy", 0, |_| 0);
            }
        }
    }
    s.truncate(base);
}

// AccessoryUtil.checkAccessoryBounds multiplies Size componentwise *after*
// rotating a unit corner. The two extreme coordinates on each axis suffice.
fn fits(s: S, state: c_int, handle: c_int, cf: c_int, target: c_int) -> bool {
    let pos = vector(s, cf, c"Position");
    let size = vector(s, handle, c"Size");
    let origin = vector(s, target, c"WorldPosition");
    let bounds = vector(s, state, c"bounds");
    let offset = vector(s, state, c"offset");
    let axes = [c"RightVector", c"UpVector", c"LookVector"].map(|key| vector(s, cf, key));
    (0..3).all(|i| {
        let extent = size[i] * axes.iter().map(|axis| axis[i].abs() * 0.5).sum::<f32>();
        let center = origin[i] + offset[i];
        pos[i] - extent >= center - bounds[i] * 0.5 && pos[i] + extent <= center + bounds[i] * 0.5
    })
}

// MeshPartTool.renderBorderedBox and renderLinks. The twelve edges share
// the same adornee as the translucent box and stay fixed while the item moves.
fn show_bounds(s: S, state: c_int) {
    let target = s.field(state, c"target");
    let body = s.field(target, c"Parent");
    let inverse = s.method(s.field(body, c"CFrame"), c"Inverse", 1, |_| 0);
    let relative = s.method(s.field(target, c"WorldCFrame"), c"ToWorldSpace", 1, |s| {
        s.dup(inverse);
        1
    });
    let pos = vector(s, relative, c"Position");
    let offset = vector(s, state, c"offset");
    let size = vector(s, state, c"bounds");
    let center = std::array::from_fn(|i| pos[i] + offset[i]);
    s.truncate(body);
    let adorn = |class| {
        let item = new_instance(s, class);
        s.dup(body);
        s.set(item, c"Adornee");
        unsafe { (api().pushboolean)(s.0, 0) };
        s.set(item, c"Archivable");
        item
    };
    let box_ = adorn("BoxHandleAdornment");
    s.dup(box_);
    s.set(state, c"box");
    s.field(state, c"bounds");
    s.set(box_, c"Size");
    s.num(0.8);
    s.set(box_, c"Transparency");
    translation(s, center);
    s.set(box_, c"CFrame");
    s.truncate(box_);
    for axis in 0..3 {
        for mask in 0..8 {
            if mask & (1 << axis) != 0 {
                continue;
            }
            let start = std::array::from_fn(|i| {
                center[i] + size[i] * if mask & (1 << i) == 0 { -0.5 } else { 0.5 }
            });
            let mut end = start;
            end[axis] += size[axis];
            let line = adorn("LineHandleAdornment");
            s.num(size[axis].into());
            s.set(line, c"Length");
            s.num(5.);
            s.set(line, c"Thickness");
            s.int(1);
            s.set(line, c"ZIndex");
            push_with(s, 0, &Value::Color3([0.; 3]));
            s.set(line, c"Color3");
            s.truncate(line);
            look_at(s, start, end);
            s.set(line, c"CFrame");
            parent(s, line, box_);
            s.truncate(box_);
        }
    }
    parent(s, box_, s.service(c"CoreGui"));
    s.truncate(state);
}

fn adjust(s: S, state: c_int) {
    let handle = s.field(state, c"handle");
    let target = s.field(state, c"target");
    let mount = s.field(state, c"mount");
    let cf = s.field(handle, c"CFrame");
    s.method(cf, c"ToObjectSpace", 1, |s| {
        s.field(target, c"WorldCFrame");
        1
    });
    s.set(mount, c"CFrame");
    let valid = fits(s, state, handle, cf, target);
    let previous = s.field(state, c"valid");
    if s.kind(previous) != T_NIL && (unsafe { (api().toboolean)(s.0, previous) } != 0) == valid {
        return;
    }
    unsafe { (api().pushboolean)(s.0, i32::from(valid)) };
    s.set(state, c"valid");
    let box_ = s.field(state, c"box");
    if s.kind(box_) != T_NIL {
        let color = if valid { [0., 0., 1.] } else { [1., 0., 0.] };
        push_with(s, 0, &Value::Color3(color));
        s.set(box_, c"Color3");
    }
    let request = s.number(s.field(state, c"request")) as u64;
    send(request, Message::AccessoryFitState(Update::Bounds(valid)));
}

unsafe extern "C-unwind" fn changed(l: L) -> c_int {
    let s = S(l);
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) == T_TABLE && s.kind(s.field(state, c"handle")) != T_NIL {
        adjust(s, state);
        wire::moved(s, state);
        snapshot::refresh(s, state);
    }
    0
}

fn position(s: S, model: c_int, source: c_int) {
    let base = s.top();
    let cf = s.field(source, c"CFrame");
    let mut pos = vector(s, cf, c"Position");
    let size = s.method(model, c"GetExtentsSize", 1, |_| 0);
    pos[0] -= vector(s, source, c"Size")[0] + s.number(s.field(size, c"X")) as f32;
    let point = push_with(s, 0, &Value::Vector3(pos));
    let rotated = s.method(cf, c"VectorToWorldSpace", 1, |s| {
        s.dup(point);
        1
    });
    let frame = translation(s, read_vec3(s, rotated, [c"X", c"Y", c"Z"]));
    s.method(model, c"SetPrimaryPartCFrame", 0, |s| {
        s.dup(frame);
        1
    });
    s.truncate(base);
}

fn create_mesh(s: S, request: u64, context: &str, id: &str, fidelity: &CStr, done: CFn) {
    s.truncate(0);
    let insert = s.service(c"InsertService");
    let enums = s.global(c"Enum");
    let collision = s.field(s.field(enums, c"CollisionFidelity"), fidelity);
    let render = s.field(s.field(enums, c"RenderFidelity"), c"Automatic");
    service_call(
        s,
        request,
        s.str(context),
        insert,
        c"CreateMeshPartAsync",
        &[s.str(id), collision, render],
        done,
    );
}

fn attach(s: S, state: c_int, handle: c_int, model: c_int, target: c_int, custom: bool) {
    if !cage::align(s, handle, target, model, custom) {
        let mount = s.field(state, c"mount");
        let target_cf = s.field(target, c"WorldCFrame");
        let inverse = s.method(s.field(mount, c"CFrame"), c"Inverse", 1, |_| 0);
        s.method(target_cf, c"ToWorldSpace", 1, |s| {
            s.dup(inverse);
            1
        });
        s.set(handle, c"CFrame");
    }
}

fn prepare(s: S, state: c_int, model: c_int, name: &str, custom: bool) {
    // Keep the unmodified body separate from the workspace gizmos and opacity.
    s.method(model, c"Clone", 1, |_| 0);
    s.set(state, c"body");
    let source = s.field(state, c"source");
    position(s, model, source);
    let target = s.method(model, c"FindFirstChild", 1, |s| {
        s.str(if custom { "BodyFrontAttachment" } else { name });
        unsafe { (api().pushboolean)(s.0, 1) };
        2
    });
    if !is_a(s, target, "Attachment") {
        raise(s, name);
    }
    s.dup(target);
    s.set(state, c"target");
    let handle = s.method(source, c"Clone", 1, |_| 0);
    s.dup(handle);
    s.set(state, c"handle");
    let old = find(s, handle, name);
    let mount = if s.kind(old) == T_NIL {
        let item = named(s, "Attachment", name);
        parent(s, item, handle);
        item
    } else {
        old
    };
    s.dup(mount);
    s.set(state, c"mount");
    s.truncate(handle);
    attach(s, state, handle, model, target, custom);
    s.truncate(handle);
    unsafe { (api().pushboolean)(s.0, 1) };
    s.set(handle, c"Anchored");
    parent(s, handle, model);
    for key in ["CFrame", "Size"] {
        let signal = s.method(handle, c"GetPropertyChangedSignal", 1, |s| {
            s.str(key);
            1
        });
        connect_signal(s, signal, changed);
        s.truncate(handle);
    }
    s.str("LayeredClothingEditorPreview");
    s.set(model, c"Name");
    unsafe { (api().pushboolean)(s.0, 0) };
    s.set(model, c"Archivable");
    parent(s, model, s.global(c"workspace"));
    set_selection(s, s.field(REGISTRY, c"renium.objs"), &[id_of(s, handle)]);
    s.truncate(state);
    let caged = controls::init(s, state);
    if !caged {
        show_bounds(s, state);
    }
    adjust(s, state);
}

unsafe extern "C-unwind" fn mannequin(l: L) -> c_int {
    let s = S(l);
    let request = s.number(1) as u64;
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) != T_TABLE || s.number(s.field(state, c"request")) as u64 != request {
        return 0;
    }
    if unsafe { (api().toboolean)(l, 3) } == 0 {
        release(s);
        send(
            request,
            Message::AccessoryFitState(Update::Error(s.text(4).unwrap_or_default())),
        );
    } else {
        s.truncate(state);
        let custom = is_a(s, 4, "MeshPart");
        let model = if custom {
            cage::mannequin(s, state, 4)
        } else {
            4
        };
        s.dup(model);
        s.set(state, c"model");
        prepare(s, state, model, &s.text(2).unwrap(), custom);
        preview::load(s, request);
    }
    0
}

fn is_mount(name: &str) -> bool {
    matches!(
        name.strip_suffix("Attachment").unwrap_or(name),
        "Hat"
            | "Hair"
            | "FaceFront"
            | "FaceCenter"
            | "Neck"
            | "RightCollar"
            | "LeftCollar"
            | "LeftShoulder"
            | "RightShoulder"
            | "BodyFront"
            | "BodyBack"
            | "WaistFront"
            | "WaistCenter"
            | "WaistBack"
            | "LeftGrip"
            | "RightGrip"
            | "LeftFoot"
            | "RightFoot"
    )
}

fn generate(s: S, request: u64, mesh_size: Option<[f32; 3]>) {
    let state = s.field(REGISTRY, STATE);
    let source = s.field(state, c"source");
    let edited = s.field(state, c"handle");
    let mount = s.field(state, c"mount");
    let handle = s.method(source, c"Clone", 1, |_| 0);
    let name = s.text(s.field(handle, c"Name")).unwrap();
    let point = s.text(s.field(mount, c"Name")).unwrap();
    s.truncate(handle);
    each(s, s.method(handle, c"GetChildren", 1, |_| 0), |item| {
        let key = s.text(s.field(item, c"Name")).unwrap();
        if key == "AvatarPartScaleType"
            || (is_a(s, item, "Attachment") && is_mount(&key) && key != point)
        {
            s.method(item, c"Destroy", 0, |_| 0);
        }
    });
    let scale = named(s, "StringValue", "AvatarPartScaleType");
    s.field(state, c"scale");
    s.set(scale, c"Value");
    parent(s, scale, handle);
    s.truncate(handle);
    let existing = find(s, handle, &point);
    let joint = if s.kind(existing) == T_NIL {
        let item = named(s, "Attachment", &point);
        parent(s, item, handle);
        item
    } else {
        existing
    };
    s.field(mount, c"CFrame");
    s.set(joint, c"CFrame");
    for key in [c"Size", c"CFrame"] {
        s.field(edited, key);
        s.set(handle, key);
    }
    s.truncate(handle);
    let handle = if let Some(size) = mesh_size {
        legacy::convert(s, handle, size)
    } else {
        if is_a(s, handle, "Part") {
            legacy::resize(s, source, handle);
        }
        handle
    };
    unsafe { (api().pushboolean)(s.0, 0) };
    s.set(handle, c"Anchored");
    let smooth = s.field(s.field(s.global(c"Enum"), c"SurfaceType"), c"Smooth");
    for key in [
        c"TopSurface",
        c"BottomSurface",
        c"LeftSurface",
        c"RightSurface",
        c"FrontSurface",
        c"BackSurface",
    ] {
        s.dup(smooth);
        s.set(handle, key);
    }
    s.truncate(handle);
    s.str("Handle");
    s.set(handle, c"Name");
    if !cage::publish(s, state, request, edited, handle, &name) {
        finish(s, request, handle, name);
    }
}

fn finish(s: S, request: u64, handle: c_int, name: String) {
    let accessory = named(s, "Accessory", &name);
    parent(s, handle, accessory);
    parent(s, accessory, s.global(c"workspace"));
    release(s);
    send(request, Message::AccessoryFitState(Update::Generated(name)));
}

pub(super) fn handle(l: L, request: u64, action: Action) {
    let respect_skin = matches!(action, Action::Begin { .. })
        && emulation::flag(l, c"GetFastFlag", "LayeredClothingEditorRespectAutoSkin");
    let scaled = matches!(
        action,
        Action::Cage { side: Some(_), .. } | Action::MoveCage(_)
    ) && emulation::flag(l, c"GetFastFlag", "EnableCageEditingTools_Dev");
    let model_cage = matches!(action, Action::Begin { .. })
        && emulation::flag(l, c"GetFastFlag", "UseModelCageForAccessoryFittingTool");
    let fallback = model_cage
        && emulation::flag(
            l,
            c"GetFastFlag",
            "LayeredClothingEditorMannequinCageFallback",
        );
    let result = run(l, |t| {
        let s = S(t);
        match &action {
            Action::AddPreview(id) => picker::add(s, *id),
            Action::PickPreview(active) => picker::watch(s, *active),
            Action::Release => release(s),
            Action::Cage {
                side, reset: true, ..
            } => wire::edit(s, &[], scaled, *side),
            Action::Cage { side, opacity, .. } => wire::show(s, *side, *opacity, scaled),
            Action::CageOpacity(value) => wire::opacity(s, *value),
            Action::MoveCage(edits) => wire::edit(s, edits, scaled, None),
            Action::PreviewAvatar(id) => bundle::select(s, *id),
            Action::PreviewCage(edits) => wire::preview(s, edits),
            Action::PreviewLayers(ids) => layers::select(s, ids),
            Action::PreviewThumbnail { id, wheel } => snapshot::thumbnail(s, *id, *wheel),
            Action::PreviewFrame {
                size,
                camera,
                animation,
                playhead,
            } => snapshot::configure(s, *size, *camera, *animation, *playhead),
            Action::SearchCatalog(query) => preview::search(s, query),
            Action::BringToView | Action::Focus | Action::Opacity(_) | Action::OverrideSkin(_) => {
                controls::edit(s, &action);
            }
            Action::Generate { legacy: true } if legacy::begin(s, request) => {}
            Action::Generate { .. } => generate(s, request, None),
            Action::Begin {
                part,
                attachment,
                scale,
                bounds,
                offset,
            } => {
                release(s);
                let source = instance_with(s, s.field(REGISTRY, c"renium.objs"), *part);
                unsafe { (api().createtable)(t, 0, 11) };
                let state = s.top();
                unsafe { (api().pushboolean)(t, respect_skin.into()) };
                s.set(state, c"respectSkin");
                s.dup(source);
                s.set(state, c"source");
                s.int(request as i64);
                s.set(state, c"request");
                s.str(scale);
                s.set(state, c"scale");
                push_with(s, 0, &Value::Vector3(*bounds));
                s.set(state, c"bounds");
                push_with(s, 0, &Value::Vector3(*offset));
                s.set(state, c"offset");
                s.truncate(state);
                s.set(REGISTRY, STATE);
                if model_cage {
                    let layer = by_class(s, source, "WrapLayer");
                    if !fallback || s.kind(layer) != T_NIL {
                        let id = s.text(s.field(layer, c"ReferenceMeshId")).unwrap();
                        if !fallback || !id.is_empty() {
                            create_mesh(
                                s,
                                request,
                                attachment,
                                &id,
                                c"PreciseConvexDecomposition",
                                mannequin,
                            );
                            return;
                        }
                    }
                }
                s.truncate(0);
                let insert = s.service(c"InsertService");
                service_call(
                    s,
                    request,
                    s.str(attachment),
                    insert,
                    c"LoadLocalAsset",
                    &[s.str(MANNEQUIN)],
                    mannequin,
                );
            }
        }
    });
    if let Err(e) = result {
        send(request, Message::AccessoryFitState(Update::Error(e)));
    }
}
