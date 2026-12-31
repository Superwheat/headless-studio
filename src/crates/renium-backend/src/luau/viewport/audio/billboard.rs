//! BillboardInput.projectBillboard and OcclusionUtil. Query the focused
//! camera in its own pixel space, including during Play and device emulation.
use super::*;
use renium_ipc::{AudioIcon, AudioPointer};

pub(super) struct Camera {
    camera: c_int,
    eye: [f32; 3],
    pub size: [f32; 2],
    state: c_int,
}

impl Camera {
    pub(super) fn open(s: S, state: c_int) {
        s.service(c"UserInputService");
        s.set(state, c"input");
        s.pop(1);
        // Reuse a single ray filter for this view, resetting its exclusions per ray.
        let params = s.call_global(c"RaycastParams", c"new", 1, |_| 0);
        s.field(s.field(s.global(c"Enum"), c"RaycastFilterType"), c"Exclude");
        s.set(params, c"FilterType");
        unsafe { (api().pushboolean)(s.0, 1) };
        s.set(params, c"IgnoreWater");
        s.truncate(params);
        unsafe {
            (api().createtable)(s.0, 0, 0);
            (api().pushcclosurek)(s.0, occluded, c"occlusion".as_ptr(), 2, std::ptr::null())
        };
        s.set(state, c"occlusion");
        s.pop(1);
    }

    pub(super) fn current(s: S, state: c_int) -> Option<Self> {
        unsafe { (api().pushnil)(s.0) };
        s.set(state, c"players");
        let camera = s.field(s.global(c"workspace"), c"CurrentCamera");
        if s.kind(camera) == T_NIL {
            return None;
        }
        let eye = vector(s, s.field(s.field(camera, c"CFrame"), c"Position"));
        let viewport = s.field(camera, c"ViewportSize");
        let size = [c"X", c"Y"].map(|key| s.number(s.field(viewport, key)) as f32);
        s.truncate(camera);
        Some(Self {
            camera,
            eye,
            size,
            state,
        })
    }

    // BillboardInput.getHoverPoint. A left press by itself does not count
    // as the camera capturing the pointer at the current position.
    pub(super) fn pointer(&self, s: S) -> AudioPointer {
        let input = s.field(self.state, c"input");
        let mode = s.field(input, c"MouseBehavior");
        let pointer = match bytes(s, s.field(mode, c"Name")) {
            b"LockCenter" => AudioPointer::Center,
            b"LockCurrentPosition" => {
                let buttons = s.method(input, c"GetMouseButtonsPressed", 1, |_| 0);
                let mut pointer = AudioPointer::Cursor;
                avatar::each(s, buttons, |button| {
                    if bytes(s, s.field(s.field(button, c"UserInputType"), c"Name"))
                        != b"MouseButton1"
                    {
                        pointer = AudioPointer::Captured;
                    }
                });
                pointer
            }
            _ => AudioPointer::Cursor,
        };
        s.truncate(input - 1);
        pointer
    }

    pub(super) fn project(
        &self,
        s: S,
        source: c_int,
        position: c_int,
        id: InstanceId,
        selected: bool,
        extra: f32,
    ) -> Option<AudioIcon> {
        let point = s.method(self.camera, c"WorldToViewportPoint", 1, |s| {
            s.dup(position);
            1
        });
        let center @ [x, y, depth] = vector(s, point);
        s.pop(1);
        // Cull before raycasting with the largest NamesPanel (160 × 120)
        // plus the icon radius and gap. The shell knows the measured canvas.
        let [w, h] = self.size;
        let (mx, my) = (80. + extra, 139. + extra);
        if depth <= 0. || x < -mx || x > w + mx || y < -my || y > h + my {
            return None;
        }
        let [x, y, z] = vector(s, position);
        let [a, b, c] = self.eye;
        let distance = ((x - a).powi(2) + (y - b).powi(2) + (z - c).powi(2)).sqrt();
        let occluded = !selected && distance > 30. && {
            s.field(self.state, c"occlusion");
            s.dup(source);
            s.dup(position);
            s.dup(self.camera);
            s.dup(self.state);
            unsafe { (api().call)(s.0, 4, 1) };
            let blocked = unsafe { (api().toboolean)(s.0, -1) } != 0;
            s.pop(1);
            blocked
        };
        Some(AudioIcon {
            source: id,
            center,
            far: distance >= 100.,
            occluded,
        })
    }
}

// Use a separate Luau stack frame for the ray filter, independent of how deep
// the tracker is in resolving PositionInstance and the source's world frame.
unsafe extern "C-unwind" fn occluded(l: L) -> c_int {
    let s = S(l);
    let params = s.dup(GLOBALS - 1);
    s.dup(GLOBALS - 2);
    s.set(params, c"FilterDescendantsInstances");
    let exclude = |instance| {
        s.method(params, c"AddToFilter", 0, |s| {
            s.dup(instance);
            1
        });
    };
    let part = if is(s, 1, "Attachment") {
        s.field(1, c"Parent")
    } else {
        1
    };
    if s.kind(part) != T_NIL && !is(s, part, "Terrain") {
        let model = s.field(part, c"Parent");
        if is(s, part, "BasePart") && is(s, model, "Model") && !is(s, model, "Workspace") {
            avatar::each(s, s.method(model, c"GetChildren", 1, |_| 0), |child| {
                if is(s, child, "BasePart") {
                    exclude(child);
                }
            });
        } else {
            exclude(part);
        }
    }
    s.truncate(params);
    let mut players = s.field(4, c"players");
    if s.kind(players) == T_NIL {
        players = s.method(s.service(c"Players"), c"GetPlayers", 1, |_| 0);
        s.dup(players);
        s.set(4, c"players");
    }
    avatar::each(s, players, |player| {
        let character = s.field(player, c"Character");
        if s.kind(character) != T_NIL {
            exclude(character);
        }
    });
    s.truncate(params);
    let workspace = s.global(c"workspace");
    let eye = s.field(s.field(3, c"CFrame"), c"Position");
    let [a, b, c] = vector(s, eye);
    let [x, y, z] = vector(s, 2);
    let direction = s.call_global(c"Vector3", c"new", 1, |s| {
        for v in [x - a, y - b, z - c] {
            s.num(v.into());
        }
        3
    });
    let mut transmission = 1.;
    let mut blocked = true;
    // After ten translucent hits one final ray decides whether anything remains.
    for i in 0..=10 {
        s.truncate(direction);
        let hit = s.method(workspace, c"Raycast", 1, |s| {
            s.dup(eye);
            s.dup(direction);
            s.dup(params);
            3
        });
        if s.kind(hit) == T_NIL {
            blocked = false;
            break;
        }
        let object = s.field(hit, c"Instance");
        transmission *= s.number(s.field(object, c"Transparency"));
        if i == 10 || 1. - transmission > 0.8 {
            break;
        }
        exclude(object);
    }
    unsafe { (api().pushboolean)(l, blocked.into()) };
    1
}
