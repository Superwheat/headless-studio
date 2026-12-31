//! StudioCameraUI shares settings but subscribes to focus on each camera's VM.
use super::*;
use renium_ipc::emulation::CameraPanel;

const SLOTS: [&CStr; 5] = [
    c"renium.cameraModel",
    c"renium.cameraSpeed",
    c"renium.orbitSpeed",
    c"renium.cameraLock",
    c"renium.showCameraSpeed",
];

fn settings(s: S) -> c_int {
    s.global(c"settings");
    unsafe { (api().call)(s.0, 0, 1) };
    s.field(s.top(), c"Studio")
}

unsafe extern "C-unwind" fn changed(l: L) -> c_int {
    let s = S(l);
    publish(s, settings(s), false);
    0
}

unsafe extern "C-unwind" fn show_speed(l: L) -> c_int {
    if tracked(l) {
        emit(0, Update::ShowCameraSpeed);
    }
    0
}

unsafe extern "C-unwind" fn focused(l: L) -> c_int {
    if tracked(l) {
        let point = read_vec3(S(l), 1, [c"X", c"Y", c"Z"]);
        emit(0, Update::CameraFocus(point));
    }
    0
}

pub(in super::super) fn watch_service(s: S, separate: bool) {
    let (slot, signal, callback): (_, _, CFn) = if separate {
        (c"renium.cameraFocus", c"PointFocused", focused)
    } else {
        (SLOTS[4], c"ShowCameraSpeed", show_speed)
    };
    if s.kind(s.field(REGISTRY, slot)) == T_NIL {
        let service = s.service(c"StudioCameraService");
        connect_signal(s, s.field(service, signal), callback);
        s.set(REGISTRY, slot);
    }
}

fn navigation_is(s: S, studio: c_int, name: &[u8]) -> bool {
    let model = s.field(studio, c"CameraNavigationModel");
    let matches = bytes(s, s.field(model, c"Name")) == name;
    s.pop(2);
    matches
}

// Main.enterOrbit waits until the camera controller has applied the navigation change.
unsafe extern "C-unwind" fn set_grasp(l: L) -> c_int {
    let s = S(l);
    if navigation_is(s, settings(s), b"IndustryCompatible") {
        let service = s.service(c"StudioCameraService");
        s.dup(GLOBALS - 1);
        s.set(service, c"GraspDistance");
    }
    0
}

fn enter_orbit(s: S) {
    let ws = s.global(c"workspace");
    let cam = s.field(ws, c"CurrentCamera");
    if s.kind(cam) != T_NIL
        && let Some(depth) = viewport::selection_depth(s, ws, cam).0
    {
        let service = s.service(c"StudioCameraService");
        s.method(s.field(service, c"UpdateUI"), c"Once", 0, |s| {
            s.num(depth);
            unsafe {
                (api().pushcclosurek)(s.0, set_grasp, c"enterOrbit".as_ptr(), 1, std::ptr::null())
            };
            1
        });
    }
}

fn publish(s: S, studio: c_int, mount: bool) {
    let panel = if s.kind(s.field(REGISTRY, SLOTS[2])) != T_NIL {
        if flag(s.0, c"GetEngineFeature", "SupportOrthoCameraApi") {
            CameraPanel::AxisOrtho
        } else {
            CameraPanel::Axis
        }
    } else if s.kind(s.field(REGISTRY, SLOTS[4])) != T_NIL {
        CameraPanel::Slider
    } else {
        CameraPanel::Studio
    };
    let industry = navigation_is(s, studio, b"IndustryCompatible");
    let speed = s.number(s.field(studio, c"Camera Speed")) as f32;
    let locked =
        unsafe { (api().toboolean)(s.0, s.field(studio, c"CameraNavigationModelLocked")) != 0 };
    let orbit = s.number(s.field(studio, c"Camera Orbit Speed")) as f32;
    emit(
        0,
        Update::CameraUi {
            panel,
            speed_tip: panel.axis()
                && flag(
                    s.0,
                    c"GetEngineFeature",
                    "NewCameraControls_AxisCameraUpdate",
                ),
            industry,
            locked,
            speed,
            orbit,
        },
    );
    if !mount && panel != CameraPanel::Studio {
        emit(0, Update::ShowCameraSpeed);
    }
}

pub(super) fn execute(l: L, request: u64, op: &Request) {
    let feature = |name| flag(l, c"GetEngineFeature", name);
    let separate = feature("NewCameraControls_StudioCameraUI");
    if !separate && !feature("NewCameraControls") {
        return;
    }
    let axis = !separate && feature("NewCameraControls_AxisCamera");
    if let Err(e) = run(l, |t| {
        let s = S(t);
        let studio = settings(s);
        match op {
            Request::Access => {
                disconnect(s, &SLOTS);
                for (slot, property) in SLOTS
                    .into_iter()
                    .zip([
                        "CameraNavigationModel",
                        "Camera Speed",
                        "Camera Orbit Speed",
                        "CameraNavigationModelLocked",
                    ])
                    .take(if axis { 4 } else { 2 })
                {
                    watch_property(s, studio, property, changed);
                    s.set(REGISTRY, slot);
                    s.pop(1);
                }
                watch_service(s, separate);
                publish(s, studio, true);
            }
            Request::CameraModel(choice) => {
                if let Some(industry) = choice {
                    let enter = axis && *industry && navigation_is(s, studio, b"Roblox");
                    let models = s.field(s.global(c"Enum"), c"CameraNavigationModel");
                    s.field(
                        models,
                        if *industry {
                            c"IndustryCompatible"
                        } else {
                            c"Roblox"
                        },
                    );
                    s.set(studio, c"CameraNavigationModel");
                    if enter {
                        s.truncate(studio);
                        enter_orbit(s);
                    }
                }
                if axis {
                    unsafe { (api().pushboolean)(t, choice.is_some().into()) };
                    s.set(studio, c"CameraNavigationModelLocked");
                }
            }
            Request::CameraSpeed { orbit, value } => {
                s.num(value.clamp(0.1, if axis { 40. } else { 20. }) as f64);
                s.set(
                    studio,
                    if axis && *orbit {
                        c"Camera Orbit Speed"
                    } else {
                        c"Camera Speed"
                    },
                );
            }
            _ => unreachable!(),
        }
    }) {
        fail(request, &e);
    }
}
