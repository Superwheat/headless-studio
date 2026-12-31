//! ConstraintToolModel #6–11 and #25. The two endpoints reuse their CoreGui handles.
use super::*;

// _updateAttachment creates a non-archivable assembly only on a target change.
pub(in super::super) unsafe extern "C-unwind" fn ghost(l: L) -> c_int {
    let s = S(l);
    if !is_a(s, 1, "BasePart") {
        return 0;
    }
    let primary = s.method(1, c"Clone", 1, |_| 0);
    if s.kind(primary) == T_NIL {
        return 0;
    }
    let model = avatar::named(s, "Model", "GhostAssembly");
    push_with(s, 0, &Value::Bool(false));
    s.set(model, c"Archivable");
    parent(s, primary, model);
    s.dup(primary);
    s.set(model, c"PrimaryPart");
    let connected = s.method(1, c"GetConnectedParts", 1, |s| {
        push_with(s, 0, &Value::Bool(true));
        1
    });
    each(s, connected, |part| {
        let clone = s.method(part, c"Clone", 1, |_| 0);
        if s.kind(clone) != T_NIL {
            parent(s, clone, model);
        }
    });
    parent(s, model, s.field(s.global(c"workspace"), c"CurrentCamera"));
    s.dup(model);
    1
}

// DragHelper.updateTiltRotateNew uses the first signed basis vector nearest
// camera right (T) or surface up (R). Attachments use local +Y for R.
pub(in super::super) unsafe extern "C-unwind" fn turn(l: L) -> c_int {
    let s = S(l);
    let tilt = unsafe { (api().toboolean)(l, 3) } != 0;
    let (mut axis, mut sign) = (usize::from(!tilt), 1.);
    if (tilt || s.top() == 4) && s.kind(1) != T_NIL {
        let base = read_cframe(s, 1);
        let target = read_cframe(s, if tilt { 2 } else { 4 });
        let mut best = -1.;
        for i in 0..3 {
            let dot = [3, 6, 9]
                .into_iter()
                .map(|r| base[r + i] * target[r + usize::from(!tilt)])
                .sum::<f32>();
            if dot.abs() > best {
                best = dot.abs();
                axis = i;
                sign = dot.signum();
            }
        }
    }
    let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
    let mut quarter = [0.; 12];
    quarter[3 + 4 * axis] = 1.;
    quarter[3 + a * 3 + b] = -sign;
    quarter[3 + b * 3 + a] = sign;
    push_with(s, 0, &Value::CFrame(quarter));
    1
}

// CFrame.Angles(0,-pi/2,0) and CFrame.Angles(pi/2,0,0) just permute columns.
fn arrow(mut cf: [f32; 12], axis: usize, offset: f32) -> [f32; 12] {
    for i in 0..3 {
        let r = 3 + i * 3;
        cf[i] += cf[r + axis] * offset;
        cf.swap(r + axis, r + 2);
        cf[r + 2] = -cf[r + 2];
    }
    cf
}

pub(in super::super) unsafe extern "C-unwind" fn axes(l: L) -> c_int {
    let s = S(l);
    let scale = s.number(3);
    let visible = s.kind(4) != T_NIL;
    let valid = unsafe { (api().toboolean)(l, 5) } != 0;
    let resize = unsafe { (api().toboolean)(l, 6) } != 0;
    let cf = visible.then(|| read_cframe(s, 4));
    for (i, key) in [c"ball", c"shaftRight", c"shaftTop", c"tipRight", c"tipTop"]
        .into_iter()
        .enumerate()
    {
        s.truncate(6);
        let mut item = s.field(1, key);
        let new = s.kind(item) == T_NIL;
        let top = i == 2 || i == 4;
        let (class, radius, height) = match i {
            0 => ("SphereHandleAdornment", 0.14, 0.),
            1 | 2 => ("CylinderHandleAdornment", 0.02, 1.),
            _ => ("ConeHandleAdornment", 0.05, 0.2),
        };
        if new {
            if !visible {
                return 0;
            }
            item = new_instance(s, class);
            s.dup(item);
            s.set(1, key);
            s.field(s.global(c"workspace"), c"Terrain");
            s.set(item, c"Adornee");
            s.truncate(item);
            push_with(s, 0, &Value::Bool(true));
            s.set(item, c"AlwaysOnTop");
            s.int(1);
            s.set(item, c"ZIndex");
            if i != 0 {
                connection::color(s, item, c"Color3", [255, if top { 170 } else { 255 }, 0]);
            }
        }
        if new || resize {
            s.num(radius * scale);
            s.set(item, c"Radius");
            if i != 0 {
                s.num(height * scale);
                s.set(item, c"Height");
            }
        }
        push_with(s, 0, &Value::Bool(visible));
        s.set(item, c"Visible");
        if let Some(cf) = cf {
            let pose = if i == 0 {
                connection::color(
                    s,
                    item,
                    c"Color3",
                    if valid { [0, 255, 0] } else { [255, 0, 0] },
                );
                cf
            } else {
                arrow(
                    cf,
                    usize::from(top),
                    scale as f32 * if i < 3 { 0.15 } else { 0.65 },
                )
            };
            push_with(s, 0, &Value::CFrame(pose));
            s.set(item, c"CFrame");
        }
        if new {
            parent(s, item, 2);
        }
    }
    0
}
