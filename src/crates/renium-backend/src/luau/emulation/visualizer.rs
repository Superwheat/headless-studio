//! UserInputPlayback InputVisualizer. The overlay and its connections live only
//! in the playing client's Lua registry, even when multiple clients are open.
use super::*;

mod key_bar;

const STATE: &CStr = c"renium.inputVisualizer";

pub(super) fn table(s: S) -> c_int {
    unsafe { (api().createtable)(s.0, 0, 4) };
    s.top()
}

fn nil(s: S) {
    unsafe { (api().pushnil)(s.0) };
}

pub(super) fn pair(s: S, obj: c_int, field: &CStr, module: &CStr, ctor: &CStr, x: f64, y: f64) {
    s.call_global(module, ctor, 1, |s| {
        s.num(x);
        s.num(y);
        2
    });
    s.set(obj, field);
    s.pop(1);
}

pub(super) fn offset(s: S, obj: c_int, field: &CStr, x: f64, y: f64) {
    pair(s, obj, field, c"UDim2", c"fromOffset", x, y);
}

fn enumeration(s: S, obj: c_int, field: &CStr, ty: &CStr, value: &CStr) {
    s.field(s.field(s.global(c"Enum"), ty), value);
    s.set(obj, field);
    s.pop(2);
}

pub(super) fn color(s: S, obj: c_int, field: &CStr, rgb: [i64; 3]) {
    s.call_global(c"Color3", c"new", 1, |s| {
        for v in rgb {
            s.int(v);
        }
        3
    });
    s.set(obj, field);
    s.pop(1);
}

pub(super) fn child(s: S, parent: c_int, class: &str) -> c_int {
    let obj = new_instance(s, class);
    s.dup(parent);
    s.set(obj, c"Parent");
    obj
}

fn image(s: S, parent: c_int, path: &str, width: f64) -> c_int {
    let label = child(s, parent, "ImageLabel");
    s.str(path);
    s.set(label, c"Image");
    s.int(1);
    s.set(label, c"BackgroundTransparency");
    pair(s, label, c"AnchorPoint", c"Vector2", c"new", 0.5, 0.5);
    offset(s, label, c"Size", width, width);
    label
}

pub(super) fn mount(s: S, manager: c_int) {
    unmount(s);
    let state = table(s);
    s.dup(state);
    s.set(REGISTRY, STATE);
    table(s);
    s.set(state, c"rings");
    let gui = child(s, s.service(c"CoreGui"), "ScreenGui");
    s.str("InputVisualizer");
    s.set(gui, c"Name");
    s.int(1000);
    s.set(gui, c"DisplayOrder");
    s.dup(gui);
    s.set(state, c"gui");
    key_bar::mount(s, state, gui);
    let cursor = image(
        s,
        gui,
        "rbxasset://textures/UserInputPlaybackPlugin/ArrowCursor.png",
        64.,
    );
    color(s, cursor, c"ImageColor3", [0, 1, 0]);
    s.set(state, c"cursor");
    s.truncate(state);
    let input = s.service(c"UserInputService");
    let run = s.service(c"RunService");
    for (owner, name, cb) in [
        (input, c"InputBegan", began as CFn),
        (input, c"InputChanged", changed),
        (input, c"InputEnded", released),
        (run, c"RenderStepped", step),
        (manager, c"PlaybackCompleted", ended),
    ] {
        connect(s, owner, name, cb);
        s.set(state, name);
        s.truncate(run);
    }
    s.truncate(manager);
}

pub(super) fn unmount(s: S) {
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) != T_NIL {
        nil(s);
        s.set(REGISTRY, STATE);
        for name in [
            c"InputBegan",
            c"InputChanged",
            c"InputEnded",
            c"RenderStepped",
            c"PlaybackCompleted",
        ] {
            let conn = s.field(state, name);
            if s.kind(conn) != T_NIL {
                s.method(conn, c"Disconnect", 0, |_| 0);
            }
            s.truncate(state);
        }
        let gui = s.field(state, c"gui");
        if s.kind(gui) != T_NIL {
            s.method(gui, c"Destroy", 0, |_| 0);
        }
        mouse_icon(s, c"None");
    }
    s.truncate(state - 1);
}

fn mouse_icon(s: S, value: &CStr) {
    enumeration(
        s,
        s.service(c"UserInputService"),
        c"OverrideMouseIconBehavior",
        c"OverrideMouseIconBehavior",
        value,
    );
}

fn name(s: S, obj: c_int) -> String {
    let result = s.text(s.field(obj, c"Name")).unwrap_or_default();
    s.pop(1);
    result
}

fn pointer(s: S, kind: &str) {
    if kind == "Touch" {
        s.dup(1);
    } else {
        s.str(kind);
    }
}

fn lookup(s: S, state: c_int, kind: &str) -> c_int {
    pointer(s, kind);
    unsafe { (api().rawget)(s.0, state) };
    s.top()
}

fn position(s: S, ring: c_int) {
    let pos = s.field(1, c"Position");
    let x = s.number(s.field(pos, c"X"));
    let y = s.number(s.field(pos, c"Y"));
    s.truncate(pos - 1);
    offset(s, ring, c"Position", x, y);
}

unsafe extern "C-unwind" fn began(l: L) -> c_int {
    let s = S(l);
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) == T_NIL {
        return 0;
    }
    let kind = name(s, s.field(1, c"UserInputType"));
    if kind == "Keyboard"
        || matches!(
            kind.strip_prefix("Gamepad")
                .and_then(|n| n.parse::<u8>().ok()),
            Some(1..=8)
        )
    {
        key_bar::press(s, state);
        return 0;
    }
    if !matches!(kind.as_str(), "MouseButton1" | "MouseButton2" | "Touch")
        || s.kind(lookup(s, state, &kind)) != T_NIL
    {
        return 0;
    }
    s.truncate(state);
    let ring = image(
        s,
        s.field(state, c"gui"),
        "rbxasset://textures/UserInputPlaybackPlugin/Ring.png",
        1.,
    );
    position(s, ring);
    if kind == "MouseButton2" {
        color(s, ring, c"ImageColor3", [1, 1, 0]);
    }
    pointer(s, &kind);
    s.dup(ring);
    unsafe { (api().rawset)(l, state) };
    let rings = s.field(state, c"rings");
    s.dup(ring);
    let motion = table(s);
    if kind == "Touch" {
        s.int(2);
        s.set(ring, c"ZIndex");
        let tap = image(
            s,
            ring,
            "rbxasset://textures/UserInputPlaybackPlugin/TapCursor.png",
            64.,
        );
        pair(s, tap, c"Position", c"UDim2", c"fromScale", 0.5, 0.5);
        color(s, tap, c"ImageColor3", [0, 1, 0]);
        s.int(1);
        s.set(tap, c"ImageTransparency");
        s.int(1);
        s.set(motion, c"alpha");
        s.set(motion, c"tap");
        s.truncate(motion);
    }
    unsafe { (api().rawset)(l, rings) };
    0
}

unsafe extern "C-unwind" fn changed(l: L) -> c_int {
    let s = S(l);
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) == T_NIL {
        return 0;
    }
    let kind = name(s, s.field(1, c"UserInputType"));
    let active: &[&str] = match kind.as_str() {
        "MouseMovement" => {
            position(s, s.field(state, c"cursor"));
            mouse_icon(s, c"ForceHide");
            &["MouseButton1", "MouseButton2"]
        }
        "Touch" => &["Touch"],
        _ => return 0,
    };
    for key in active {
        let ring = lookup(s, state, key);
        if s.kind(ring) != T_NIL {
            position(s, ring);
        }
    }
    0
}

unsafe extern "C-unwind" fn released(l: L) -> c_int {
    let s = S(l);
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) == T_NIL {
        return 0;
    }
    let kind = name(s, s.field(1, c"UserInputType"));
    let ring = lookup(s, state, &kind);
    if s.kind(ring) != T_NIL {
        position(s, ring);
        pointer(s, &kind);
        nil(s);
        unsafe { (api().rawset)(l, state) };
        let rings = s.field(state, c"rings");
        s.dup(ring);
        unsafe { (api().rawget)(l, rings) };
        let motion = s.top();
        s.num(0.);
        s.set(motion, c"released");
    }
    0
}

// Otter's critically damped branch. A new goal retains the existing velocity.
fn spring(s: S, motion: c_int, key: &CStr, velocity: &CStr, hz: f64, goal: f64) -> f64 {
    let dt = s.number(1);
    let omega = std::f64::consts::TAU * hz;
    let x = s.number(s.field(motion, key)) - goal;
    let v = s.number(s.field(motion, velocity));
    s.pop(2);
    let decay = (-omega * dt).exp();
    let next = (v * dt + x * (omega * dt + 1.)) * decay + goal;
    let dv = (v - omega * dt * (x * omega + v)) * decay;
    let settled = (next - goal).abs() < 0.01 && dv.abs() < 0.001;
    let value = if settled { goal } else { next };
    s.num(value);
    s.set(motion, key);
    s.num(if settled { 0. } else { dv });
    s.set(motion, velocity);
    value
}

unsafe extern "C-unwind" fn step(l: L) -> c_int {
    let s = S(l);
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) == T_NIL {
        return 0;
    }
    key_bar::step(s, state);
    let rings = s.field(state, c"rings");
    nil(s);
    while unsafe { (api().next)(l, rings) } != 0 {
        let motion = s.top();
        let ring = motion - 1;
        let up = s.kind(s.field(motion, c"released")) != T_NIL;
        let width = spring(s, motion, c"width", c"vw", 1., if up { 100. } else { 50. });
        let fade = if up {
            spring(s, motion, c"fade", c"vf", 1., 1.)
        } else {
            0.
        };
        if width == 100. && fade == 1. {
            s.method(ring, c"Destroy", 0, |_| 0);
            s.dup(ring);
            nil(s);
            unsafe { (api().rawset)(l, rings) };
        } else {
            offset(s, ring, c"Size", width, width);
            s.num(fade);
            s.set(ring, c"ImageTransparency");
            let tap = s.field(motion, c"tap");
            if s.kind(tap) != T_NIL {
                let (hz, goal) = if up { (1., 1.) } else { (2.5, 0.) };
                s.num(spring(s, motion, c"alpha", c"va", hz, goal));
                s.set(tap, c"ImageTransparency");
            }
        }
        s.truncate(ring);
    }
    0
}
