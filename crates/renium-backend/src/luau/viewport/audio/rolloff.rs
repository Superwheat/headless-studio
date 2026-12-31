//! RolloffSpheresUtil. Render in the scene's depth buffer and keep every
//! adornment under non-archivable CoreGui folders, outside the document.
use super::*;
use avatar::new_instance;

pub(super) fn clear(s: S, state: c_int) {
    clear_group(s, state, c"rolloff");
}

pub(super) fn update(
    s: S,
    state: c_int,
    center: [f32; 3],
    color: [f32; 3],
    radii: [f32; 2],
) -> u32 {
    let mut group = s.field(state, c"rolloff");
    if s.kind(group) == T_NIL {
        s.pop(1);
        group = create_group(s, state, c"rolloff", "RolloffSpheres");
    }
    let folder = s.field(group, c"folder");
    let rings = flag(s, state, c"groundRings");
    let mut changed = false;
    for ((name, ring), radius) in [(c"outer", c"outerRing"), (c"inner", c"innerRing")]
        .into_iter()
        .zip(radii)
    {
        s.truncate(folder);
        let mut sphere = s.field(group, name);
        let new = s.kind(sphere) == T_NIL;
        if radius <= 0. {
            if !new {
                changed = true;
                s.method(sphere, c"Destroy", 0, |_| 0);
                unsafe { (api().pushnil)(s.0) };
                s.set(group, name);
                if rings {
                    ground::refresh(s, group, ring, center, radius, color, true);
                }
            }
            continue;
        }
        if new {
            sphere = new_instance(s, "SphereHandleAdornment");
            s.field(s.global(c"workspace"), c"Terrain");
            s.set(sphere, c"Adornee");
            s.num(0.5);
            s.set(sphere, c"Transparency");
            if flag(s, state, c"doubleSided") {
                unsafe { (api().pushboolean)(s.0, 1) };
                s.set(sphere, c"DoubleSided");
            }
        }
        let resized = new || s.number(s.field(sphere, c"Radius")) as f32 != radius;
        if resized {
            s.num(radius.into());
            s.set(sphere, c"Radius");
        }
        let moved = new || vector(s, s.field(s.field(sphere, c"CFrame"), c"Position")) != center;
        if moved {
            s.call_global(c"CFrame", c"new", 1, |s| {
                for v in center {
                    s.num(v.into());
                }
                3
            });
            s.set(sphere, c"CFrame");
        }
        s.truncate(sphere);
        let tinted = new || read_vec3(s, s.field(sphere, c"Color3"), [c"R", c"G", c"B"]) != color;
        if tinted {
            push_with(s, 0, &Value::Color3(color));
            s.set(sphere, c"Color3");
        }
        if new {
            parent(s, sphere, folder);
            s.dup(sphere);
            s.set(group, name);
        }
        let updated = resized || moved || tinted;
        changed |= updated;
        if rings {
            s.truncate(folder);
            changed |= ground::refresh(s, group, ring, center, radius, color, updated);
        }
    }
    s.truncate(group);
    let mut revision = s.number(s.field(group, c"revision")) as u32;
    if changed {
        revision = revision.wrapping_add(1);
        s.int(revision.into());
        s.set(group, c"revision");
    }
    revision
}
