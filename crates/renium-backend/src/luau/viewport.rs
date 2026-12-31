//! Snapshot the active document for the Rust viewport.
use super::*;
use avatar::is_a as is;
use renium_ipc::ViewportInfo;

mod audio;
mod lights;
pub(super) use audio::{deselect_audio, frame_audio, scrollable_at};

fn settings(s: S, name: &CStr) -> c_int {
    let get = s.global(name);
    unsafe { (api().call)(s.0, 0, 1) };
    get
}

fn flag(s: S, obj: c_int, key: &CStr) -> bool {
    let value = unsafe { (api().toboolean)(s.0, s.field(obj, key)) };
    s.pop(1);
    value != 0
}

fn orthographic(s: S, cam: c_int) -> bool {
    let yes = bytes(s, s.field(s.field(cam, c"ProjectionType"), c"Name")) == b"Orthographic";
    s.pop(2);
    yes
}

// ViewSelector/Main.getMatchingOrthographicSize converts the vertical span
// to the axis selected by the document's camera.
fn ortho_factor(s: S, cam: c_int) -> Option<f64> {
    let size = s.field(cam, c"ViewportSize");
    let height = s.number(s.field(size, c"Y"));
    if height <= 0. {
        s.truncate(size - 1);
        return None;
    }
    let aspect = s.number(s.field(size, c"X")) / height;
    let ratio = aspect * s.number(s.field(cam, c"ViewStretch"));
    let factor = match bytes(s, s.field(s.field(cam, c"OrthographicMode"), c"Name")) {
        b"Horizontal" => ratio,
        b"Diagonal" => ratio.hypot(1.),
        b"MaxAxis" => ratio.max(1.),
        _ => 1.,
    };
    s.truncate(size - 1);
    Some(factor)
}

pub(super) fn ortho_height(s: S, cam: c_int) -> Option<f32> {
    if !orthographic(s, cam) {
        return None;
    }
    let span = s.number(s.field(cam, c"OrthographicSize"));
    s.pop(1);
    Some((span / ortho_factor(s, cam)?) as f32)
}

// ViewSelector/Main.centreSelectionDepth is shared by enterOrbit and the projection toggle.
pub(super) fn selection_depth(s: S, ws: c_int, cam: c_int) -> (Option<f64>, f64) {
    let top = s.top();
    let params = s.call_global(c"RaycastParams", c"new", 1, |_| 0);
    unsafe { (api().pushboolean)(s.0, 1) };
    s.set(params, c"BruteForceAllSlow");
    s.str("StudioSelectable");
    s.set(params, c"CollisionGroup");
    let cf = s.field(cam, c"CFrame");
    let eye = s.field(cf, c"Position");
    let vec = |idx| read_vec3(s, idx, [c"X", c"Y", c"Z"]);
    let origin = vec(eye);
    let look = vec(s.field(cf, c"LookVector"));
    s.pop(1);
    let vector = |v| push_with(s, 0, &Value::Vector3(v));
    let direction = vector(look.map(|x| x * 15000.));
    let mut hit = s.method(ws, c"Raycast", 1, |s| {
        s.dup(eye);
        s.dup(direction);
        s.dup(params);
        3
    });
    if s.kind(hit) == T_NIL {
        s.truncate(eye);
        let size = vector([4.; 3]);
        let direction = vector(look.map(|x| x * 1024.));
        hit = s.method(ws, c"Blockcast", 1, |s| {
            s.dup(cf);
            s.dup(size);
            s.dup(direction);
            s.dup(params);
            4
        });
    }
    let depth = |obj| {
        vec(s.field(obj, c"Position"))
            .into_iter()
            .zip(origin)
            .zip(look)
            .map(|((v, o), d)| f64::from((v - o) * d))
            .sum::<f64>()
    };
    let result = (
        (s.kind(hit) != T_NIL).then(|| depth(hit)),
        depth(s.field(cam, c"Focus")),
    );
    s.truncate(top);
    result
}

pub(super) fn toggle_projection(l: L) -> Result<(), String> {
    run(l, |t| {
        let s = S(t);
        let ws = s.global(c"workspace");
        let cam = s.field(ws, c"CurrentCamera");
        if s.kind(cam) == T_NIL {
            return;
        }
        let types = s.field(s.global(c"Enum"), c"ProjectionType");
        if orthographic(s, cam) {
            s.field(types, c"Perspective");
            s.set(cam, c"ProjectionType");
            return;
        }
        let (hit, mut distance) = selection_depth(s, ws, cam);
        if let Some(hit_depth) = hit.filter(|d| *d > 0.) {
            distance = hit_depth;
            let service = s.service(c"StudioCameraService");
            s.num(distance);
            s.set(service, c"GraspDistance");
        }
        s.truncate(types);
        if distance > 0.
            && let Some(factor) = ortho_factor(s, cam)
        {
            let fov = s.number(s.field(cam, c"FieldOfView"));
            s.num(2. * distance * (0.5 * fov.to_radians()).tan() * factor);
            s.set(cam, c"OrthographicSize");
        }
        s.field(types, c"Orthographic");
        s.set(cam, c"ProjectionType");
    })
}

pub(super) fn read(l: L, audio: bool, inactive: bool) -> ViewportInfo {
    let mut info = ViewportInfo::default();
    if let Err(e) = run(l, |t| {
        let s = S(t);
        lights::install(s);
        s.truncate(0);
        audio::sync(s, audio, inactive, &mut info);
    }) {
        line(format_args!("viewport: {e}"));
    }
    info
}
