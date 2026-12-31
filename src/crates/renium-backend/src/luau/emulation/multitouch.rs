//! DeviceEmulator/Src/Controllers/MultiTouchController. Unlike the touch
//! sprites in Play, these guides belong to the edit VM for its whole lifetime.
use super::visualizer::{child, color, offset, pair, table};
use super::*;

const STATE: &CStr = c"renium.multiTouch";

fn frame(s: S, gui: c_int) -> c_int {
    let frame = child(s, gui, "Frame");
    pair(s, frame, c"AnchorPoint", c"Vector2", c"new", 0.5, 0.5);
    color(s, frame, c"BackgroundColor3", [0; 3]);
    frame
}

fn circle(s: S, gui: c_int, pivot: bool) {
    let obj = frame(s, gui);
    let scale = if pivot { 0.01 } else { 0.05 };
    pair(s, obj, c"Size", c"UDim2", c"fromScale", scale, scale);
    s.num(0.5);
    s.set(obj, c"BackgroundTransparency");
    child(s, obj, "UIAspectRatioConstraint");
    s.truncate(obj);
    let corner = child(s, obj, "UICorner");
    pair(s, corner, c"CornerRadius", c"UDim", c"new", 1., 0.);
    s.truncate(obj);
    if !pivot {
        let stroke = child(s, obj, "UIStroke");
        s.num(0.5);
        s.set(stroke, c"Transparency");
        s.truncate(obj);
    }
}

pub(super) fn mount(s: S) {
    if s.kind(s.field(REGISTRY, STATE)) != T_NIL {
        return;
    }
    s.truncate(0);
    let state = table(s);
    let service = s.service(c"StudioDeviceEmulatorService");
    let count = s.number(s.method(service, c"GetMaxNumTouches", 1, |_| 0)) as i64;
    s.truncate(service);
    let gui = child(s, s.service(c"CoreGui"), "ScreenGui");
    s.str("MultiTouchScreenGui");
    s.set(gui, c"Name");
    unsafe { (api().pushboolean)(s.0, 1) };
    s.set(gui, c"IgnoreGuiInset");
    unsafe { (api().pushboolean)(s.0, 0) };
    s.set(gui, c"Enabled");
    s.dup(gui);
    s.set(state, c"gui");
    circle(s, gui, true);
    s.set(state, c"pivot");
    s.truncate(gui);
    for i in 1..=count {
        s.int(i);
        let point = table(s);
        circle(s, gui, false);
        s.set(point, c"circle");
        s.truncate(point);
        frame(s, gui);
        s.set(point, c"line");
        s.truncate(point);
        unsafe { (api().rawset)(s.0, state) };
    }
    s.truncate(service);
    for field in ["IsMultiTouchEnabled", "PivotPosition"] {
        watch_property(s, service, field, positions);
    }
    connect(s, service, c"TouchPositionsChanged", positions);
    connect(s, service, c"TouchInBoundsChanged", bounds);
    s.dup(state);
    s.set(REGISTRY, STATE);
}

fn place(s: S, obj: c_int, value: c_int) -> [f64; 2] {
    let top = s.top();
    let x = s.number(s.field(value, c"x"));
    let y = s.number(s.field(value, c"y"));
    offset(s, obj, c"Position", x, y);
    let pos = s.field(obj, c"Position");
    // updateConnectingLine reads the resulting UDim offsets, including pixel rounding.
    let point = [c"X", c"Y"].map(|axis| s.number(s.field(s.field(pos, axis), c"Offset")));
    s.truncate(top);
    point
}

unsafe extern "C-unwind" fn positions(l: L) -> c_int {
    let s = S(l);
    let state = s.field(REGISTRY, STATE);
    let service = s.service(c"StudioDeviceEmulatorService");
    let gui = s.field(state, c"gui");
    let enabled = s.field(service, c"IsMultiTouchEnabled");
    let show = unsafe { (api().toboolean)(l, enabled) } != 0;
    s.set(gui, c"Enabled");
    if !show {
        return 0;
    }
    let [x, y] = place(
        s,
        s.field(state, c"pivot"),
        s.field(service, c"PivotPosition"),
    );
    for i in 1..=unsafe { (api().objlen)(l, state) } {
        s.truncate(service);
        unsafe { (api().rawgeti)(l, state, i) };
        let point = s.top();
        let pos = s.method(service, c"GetTouchPosition", 1, |s| {
            s.int(i64::from(i - 1));
            1
        });
        let [a, b] = place(s, s.field(point, c"circle"), pos);
        let line = s.field(point, c"line");
        offset(s, line, c"Size", (a - x).hypot(b - y), 0.5);
        offset(s, line, c"Position", (a + x) / 2., (b + y) / 2.);
        s.num((b - y).atan2(a - x).to_degrees());
        s.set(line, c"Rotation");
    }
    0
}

unsafe extern "C-unwind" fn bounds(l: L) -> c_int {
    let s = S(l);
    let state = s.field(REGISTRY, STATE);
    let service = s.service(c"StudioDeviceEmulatorService");
    for i in 1..=unsafe { (api().objlen)(l, state) } {
        s.truncate(service);
        unsafe { (api().rawgeti)(l, state, i) };
        let circle = s.field(s.top(), c"circle");
        let inside = s.method(service, c"GetTouchInBounds", 1, |s| {
            s.int(i64::from(i - 1));
            1
        });
        let red = unsafe { (api().toboolean)(l, inside) } == 0;
        color(s, circle, c"BackgroundColor3", [i64::from(red), 0, 0]);
    }
    0
}
