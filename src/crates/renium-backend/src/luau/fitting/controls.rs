//! WorkspaceEditorControls operates only on the active preview.
use super::*;
use renium_ipc::AccessorySkin as Skin;

fn set_skin(s: S, layer: c_int, override_weights: bool) {
    let kind = s.field(s.global(c"Enum"), c"WrapLayerAutoSkin");
    s.field(
        kind,
        if override_weights {
            c"EnabledOverride"
        } else {
            c"EnabledPreserve"
        },
    );
    s.set(layer, c"AutoSkin");
}

pub(super) fn init(s: S, state: c_int) -> bool {
    let handle = s.field(state, c"handle");
    let opacity = if is_a(s, handle, "MeshPart") {
        (100. - 100. * s.number(s.field(handle, c"Transparency"))) as f32
    } else {
        0.
    };
    let layer = by_class(s, handle, "WrapLayer");
    let skin =
        (s.kind(layer) != T_NIL).then(|| match name(s, s.field(layer, c"AutoSkin")).as_str() {
            "EnabledOverride" => Skin::Override,
            "Disabled"
                if unsafe { (api().toboolean)(s.0, s.field(state, c"respectSkin")) } != 0 =>
            {
                Skin::Disabled
            }
            "Disabled" => {
                set_skin(s, layer, true);
                Skin::Override
            }
            _ => Skin::Preserve,
        });
    let request = s.number(s.field(state, c"request")) as u64;
    send(
        request,
        Message::AccessoryFitState(Update::Controls { opacity, skin }),
    );
    s.truncate(state);
    skin.is_some()
}

pub(super) fn edit(s: S, action: &Action) {
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) != T_TABLE {
        return;
    }
    let item = s.field(state, c"handle");
    if s.kind(item) == T_NIL {
        return;
    }
    let model = s.field(item, c"Parent");
    if s.kind(model) == T_NIL {
        return;
    }
    match *action {
        Action::BringToView => bring(s, state, model),
        Action::Focus => focus(s, state, model),
        Action::OverrideSkin(enabled) => {
            set_skin(s, by_class(s, item, "WrapLayer"), enabled);
            snapshot::refresh(s, state);
        }
        Action::Opacity(percent) if is_a(s, item, "MeshPart") => {
            let value = 1. - f64::from(percent) / 100.;
            for (method, class, skip) in [
                (c"GetChildren", "BasePart", "HumanoidRootPart"),
                (c"GetDescendants", "Decal", "face"),
            ] {
                each(s, s.method(model, method, 1, |_| 0), |part| {
                    if is_a(s, part, class) && name(s, part) != skip {
                        s.num(value);
                        s.set(part, c"Transparency");
                    }
                });
            }
        }
        _ => {}
    }
}

fn bring(s: S, state: c_int, model: c_int) {
    let camera = by_class(s, s.global(c"workspace"), "Camera");
    if s.kind(camera) == T_NIL {
        return;
    }
    let cf = s.field(camera, c"CFrame");
    let pos = vector(s, cf, c"Position");
    let look = vector(s, cf, c"LookVector");
    let size = s.method(model, c"GetExtentsSize", 1, |_| 0);
    let distance = 2. * s.number(s.field(size, c"X")) as f32;
    let point = push_with(
        s,
        0,
        &Value::Vector3(std::array::from_fn(|i| pos[i] + look[i] * distance)),
    );
    s.method(model, c"MoveTo", 0, |s| {
        s.dup(point);
        1
    });
    // Let MoveTo settle for one frame. A closed or replaced editor must
    // never turn a new mannequin or take over the camera.
    s.truncate(camera);
    s.call_global(c"task", c"delay", 0, |s| {
        s.num(0.);
        unsafe {
            (api().pushcclosurek)(
                s.0,
                turn,
                c"bringAvatarToView".as_ptr(),
                0,
                std::ptr::null(),
            )
        };
        s.field(state, c"request");
        s.dup(camera);
        4
    });
}

unsafe extern "C-unwind" fn turn(l: L) -> c_int {
    let s = S(l);
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) != T_TABLE || s.number(s.field(state, c"request")) != s.number(1) {
        return 0;
    }
    let model = s.field(state, c"model");
    let pos = vector(
        s,
        s.method(model, c"GetPrimaryPartCFrame", 1, |_| 0),
        c"Position",
    );
    let [x, _, z] = vector(s, s.field(2, c"CFrame"), c"Position");
    // Flattening the camera target gives the same Y-up basis as AvatarUtil#5.
    s.truncate(model);
    let cf = look_at(s, pos, [x, pos[1], z]);
    s.method(model, c"SetPrimaryPartCFrame", 0, |s| {
        s.dup(cf);
        1
    });
    s.truncate(model);
    focus(s, state, model);
    s.truncate(state);
    adjust(s, state);
    0
}

fn focus(s: S, state: c_int, model: c_int) {
    let camera = by_class(s, s.global(c"workspace"), "Camera");
    let mut root = s.field(model, c"PrimaryPart");
    if s.kind(root) == T_NIL {
        root = find(s, model, "HumanoidRootPart");
    }
    if s.kind(camera) == T_NIL || s.kind(root) == T_NIL {
        return;
    }
    let size = s.method(model, c"GetExtentsSize", 1, |_| 0);
    let [x, _, z] = read_vec3(s, size, [c"X", c"Y", c"Z"]);
    let cf = s.field(root, c"CFrame");
    let pos = vector(s, cf, c"Position");
    let look = vector(s, cf, c"LookVector");
    look_at(
        s,
        std::array::from_fn(|i| pos[i] + look[i] * (2. * x.max(z))),
        pos,
    );
    s.set(camera, c"CFrame");
    s.dup(cf);
    s.set(camera, c"Focus");
    let request = s.number(s.field(state, c"request")) as u64;
    send(request, Message::AccessoryFitState(Update::Camera));
}
