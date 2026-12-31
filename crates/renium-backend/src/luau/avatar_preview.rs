//! AvatarSettings/Src/Util/AvatarPreview/placeAvatars. Work on the tagged
//! camera folder after the engine has applied the avatar rules.
use super::*;
use std::f32::consts::FRAC_PI_2;

pub(super) fn vector(s: S, obj: c_int, name: &CStr) -> [f32; 3] {
    let v = read_vec3(s, s.field(obj, name), [c"X", c"Y", c"Z"]);
    s.pop(1);
    v
}

pub(super) fn translation(s: S, pos: [f32; 3]) -> c_int {
    s.call_global(c"CFrame", c"new", 1, |s| {
        for x in pos {
            s.num(x.into());
        }
        3
    })
}

pub(super) fn look_at(s: S, eye: [f32; 3], target: [f32; 3]) -> c_int {
    let from = push_with(s, 0, &Value::Vector3(eye));
    let to = push_with(s, 0, &Value::Vector3(target));
    s.call_global(c"CFrame", c"lookAt", 1, |s| {
        s.dup(from);
        s.dup(to);
        2
    })
}

fn pivot(s: S, model: c_int, frame: c_int) {
    s.method(model, c"PivotTo", 0, |s| {
        s.dup(frame);
        1
    });
}

// The uppermost of the eight oriented corners is the sum of each half-axis's
// absolute projection onto world Y, measured from the part center.
fn highest_y(s: S, world: c_int, frame: c_int, size: [f32; 3]) -> Option<f32> {
    let extent = push_with(s, 0, &Value::Vector3(size));
    let hits = s.method(world, c"GetPartBoundsInBox", 1, |s| {
        s.dup(frame);
        s.dup(extent);
        2
    });
    (1..=unsafe { (api().objlen)(s.0, hits) })
        .map(|i| {
            unsafe { (api().rawgeti)(s.0, hits, i) };
            let part = s.top();
            let size = vector(s, part, c"Size");
            let cf = s.field(part, c"CFrame");
            let mut y = vector(s, cf, c"Position")[1];
            for (axis, length) in [c"RightVector", c"UpVector", c"LookVector"]
                .into_iter()
                .zip(size)
            {
                y += vector(s, cf, axis)[1].abs() * length * 0.5;
            }
            s.truncate(hits);
            y
        })
        .reduce(f32::max)
}

fn arrange(s: S, spacing: f32) -> bool {
    let world = s.global(c"workspace");
    let camera = s.field(world, c"CurrentCamera");
    let folder = s.method(camera, c"FindFirstChild", 1, |s| {
        s.str("AvatarPreview");
        1
    });
    if s.kind(folder) == T_NIL {
        return false;
    }
    let tag = s.method(folder, c"HasTag", 1, |s| {
        s.str("AvatarSettingsPreviewFolder");
        1
    });
    if unsafe { (api().toboolean)(s.0, tag) } == 0 {
        return false;
    }
    s.truncate(folder);
    let models = s.method(folder, c"GetChildren", 1, |_| 0);
    let count = unsafe { (api().objlen)(s.0, models) };
    let mut indices = Vec::new();
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    let mut x = 0.;
    for i in 1..=count {
        unsafe { (api().rawgeti)(s.0, models, i) };
        let model = s.top();
        if !super::avatar::is_a(s, model, "Model") {
            s.truncate(models);
            continue;
        }
        let humanoid = s.method(model, c"FindFirstChildWhichIsA", 1, |s| {
            s.str("Humanoid");
            1
        });
        if s.kind(humanoid) == T_NIL {
            s.truncate(models);
            continue;
        }
        indices.push(i);
        let rig = s.field(humanoid, c"RigType");
        let (body, measure) = if s.text(s.field(rig, c"Name")).as_deref() == Some("R6") {
            (model, c"GetBoundingBox")
        } else {
            (humanoid, c"ComputeR15BodyBoundingBox")
        };
        s.truncate(humanoid);
        let size = s.method(body, measure, 2, |_| 0);
        let primary = s.field(model, c"PrimaryPart");
        let origin = if s.kind(primary) == T_NIL {
            s.method(model, c"GetPivot", 1, |_| 0)
        } else {
            primary
        };
        let offset = s.method(size - 1, c"PointToObjectSpace", 1, |s| {
            s.field(origin, c"Position");
            1
        });
        let y = s.number(s.field(size, c"Y")) * 0.5 + s.number(s.field(offset, c"Y"));
        s.truncate(humanoid);
        pivot(s, model, translation(s, [x, y as f32, 0.]));

        let size = s.method(body, measure, 2, |_| 0);
        let pos = vector(s, size - 1, c"Position");
        let size = read_vec3(s, size, [c"X", c"Y", c"Z"]);
        for k in 0..3 {
            lo[k] = lo[k].min(pos[k] - size[k] * 0.5);
            hi[k] = hi[k].max(pos[k] + size[k] * 0.5);
        }
        x += size[0] + spacing;
        s.truncate(models);
    }
    if indices.is_empty() {
        return false;
    }

    let size = [0, 1, 2].map(|i| hi[i] - lo[i]);
    let center = [0, 1, 2].map(|i| (lo[i] + hi[i]) * 0.5);
    let viewport = s.field(camera, c"ViewportSize");
    let aspect = s.number(s.field(viewport, c"X")) / s.number(s.field(viewport, c"Y"));
    let fov = s.number(s.field(camera, c"FieldOfView")).to_radians();
    let height = f64::from(size[1]).max(f64::from(size[0]) / aspect);
    let distance = (height / (2. * (fov * 0.5).tan())) as f32 + size[2] * 0.5;
    let cam = s.field(camera, c"CFrame");
    let pos = vector(s, cam, c"Position");
    let look = vector(s, cam, c"LookVector");
    let mut target = [0, 1, 2].map(|i| pos[i] + look[i] * distance);
    let yaw = (look[0].atan2(look[2]) / FRAC_PI_2).round() * FRAC_PI_2;
    let front = [-yaw.sin(), 0., -yaw.cos()];
    let facing = |p: [f32; 3]| look_at(s, p, [0, 1, 2].map(|i| p[i] + front[i]));
    s.truncate(models);
    let mut frame = facing(target);
    if let Some(top) = highest_y(s, world, frame, size) {
        target[1] = top + size[1] * 0.5;
        s.truncate(models);
        frame = facing(target);
    }
    s.truncate(frame);
    let shift = translation(s, center.map(|v| -v));
    let transform = s.method(frame, c"ToWorldSpace", 1, |s| {
        s.dup(shift);
        1
    });
    for i in indices {
        unsafe { (api().rawgeti)(s.0, models, i) };
        let model = s.top();
        let pose = s.method(transform, c"ToWorldSpace", 1, |s| {
            s.method(model, c"GetPivot", 1, |_| 0);
            1
        });
        pivot(s, model, pose);
        s.truncate(transform);
    }
    let eye = [0, 1, 2].map(|i| target[i] + front[i] * distance);
    let face = [0, 1, 2].map(|i| target[i] + front[i] * size[2] * 0.5);
    s.truncate(frame);
    look_at(s, eye, face);
    s.set(camera, c"CFrame");
    s.dup(frame);
    s.set(camera, c"Focus");
    true
}

pub(super) fn place(l: L, request: u64, spacing: i32) {
    let mut placed = false;
    match run(l, |t| placed = arrange(S(t), spacing as f32)) {
        Ok(()) => send(
            request,
            renium_ipc::Message::AvatarSettingsState(if placed {
                r#"{"preview":true}"#
            } else {
                r#"{"preview":false}"#
            }),
        ),
        Err(e) => fail(request, &e),
    }
}
