//! ConstraintToolModel's transient CoreGui visuals. No render-step subscription.
use super::*;

const STATE: c_int = GLOBALS - 1;
const BLUE: [u8; 3] = [121, 172, 255];

pub(super) fn same(s: S, a: c_int, b: c_int) -> bool {
    unsafe { (api().topointer)(s.0, a) == (api().topointer)(s.0, b) }
}

pub(super) fn color(s: S, item: c_int, field: &CStr, rgb: [u8; 3]) {
    push_with(s, 0, &Value::Color3(rgb.map(|v| f32::from(v) / 255.)));
    s.set(item, field);
    s.pop(1);
}

fn callback(s: S, state: c_int, f: CFn) {
    s.dup(state);
    unsafe { (api().pushcclosurek)(s.0, f, c"constraint".as_ptr(), 1, std::ptr::null()) };
}

fn release(s: S, state: c_int, key: &CStr, method: &CStr) {
    let item = s.field(state, key);
    if s.kind(item) != T_NIL {
        s.method(item, method, 0, |_| 0);
        unsafe { (api().pushnil)(s.0) };
        s.set(state, key);
    }
    s.pop(1);
}

pub(super) fn clear(s: S, state: c_int) {
    release(s, state, c"ancestry", c"Disconnect");
    release(s, state, c"line", c"Destroy");
    unsafe { (api().pushnil)(s.0) };
    s.set(state, c"first");
}

pub(super) fn close(s: S, state: c_int) {
    clear(s, state);
    release(s, state, c"scaleLink", c"Disconnect");
    release(s, state, c"root", c"Destroy");
    unsafe { (api().pushnil)(s.0) };
    s.set(REGISTRY, TOOL);
}

fn redraw(l: L) {
    if tracked(l) {
        send(
            0,
            renium_ipc::Message::ConstraintTool {
                active: true,
                redraw: true,
            },
        );
    }
}

unsafe extern "C-unwind" fn scale(l: L) -> c_int {
    let s = S(l);
    if s.number(1) == s.number(s.field(STATE, c"scale")) {
        return 0;
    }
    s.dup(1);
    s.set(STATE, c"scale");
    let line = s.field(STATE, c"line");
    if s.kind(line) != T_NIL {
        s.num(0.05 * s.number(1));
        s.set(line, c"Radius");
        redraw(l);
    }
    0
}

unsafe extern "C-unwind" fn ancestry(l: L) -> c_int {
    let s = S(l);
    let first = s.field(STATE, c"first");
    if s.kind(first) != T_NIL {
        let inside = s.method(first, c"IsDescendantOf", 1, |s| {
            s.global(c"workspace");
            1
        });
        if unsafe { (api().toboolean)(l, inside) } == 0 {
            clear(s, STATE);
            redraw(l);
        }
    }
    0
}

pub(super) fn start(s: S, class: &str) {
    unsafe { (api().createtable)(s.0, 0, 8) };
    let state = s.top();
    s.str(class);
    s.set(state, c"class");
    s.num(1.);
    s.set(state, c"scale");
    let root = avatar::named(s, "Folder", "ConstraintTool");
    s.dup(root);
    s.set(state, c"root");
    let highlight = new_instance(s, "Highlight");
    s.num(1.);
    s.set(highlight, c"FillTransparency");
    color(s, highlight, c"OutlineColor", BLUE);
    s.field(
        s.field(s.global(c"Enum"), c"HighlightDepthMode"),
        c"AlwaysOnTop",
    );
    s.set(highlight, c"DepthMode");
    parent(s, highlight, root);
    s.dup(highlight);
    s.set(state, c"highlight");
    s.truncate(root);
    s.field(s.field(REGISTRY, c"renium.lua"), c"_constraintScale");
    callback(s, state, scale);
    unsafe { (api().call)(s.0, 1, 1) };
    s.set(state, c"scaleLink");
    parent(s, root, s.service(c"CoreGui"));
    s.dup(state);
    s.set(REGISTRY, TOOL);
    s.truncate(state);
    let selected = s.method(s.service(c"Selection"), c"Get", 1, |_| 0);
    if unsafe { (api().objlen)(s.0, selected) } == 1 {
        unsafe { (api().rawgeti)(s.0, selected, 1) };
        if is_a(s, s.top(), "BasePart") {
            anchor(s, state, s.top());
        }
    }
}

pub(super) fn anchor(s: S, state: c_int, part: c_int) {
    s.dup(part);
    s.set(state, c"first");
    s.method(s.field(part, c"AncestryChanged"), c"Connect", 1, |s| {
        callback(s, state, ancestry);
        1
    });
    s.set(state, c"ancestry");
    let line = new_instance(s, "CylinderHandleAdornment");
    push_with(s, 0, &Value::Bool(true));
    s.set(line, c"AlwaysOnTop");
    s.field(s.global(c"workspace"), c"Terrain");
    s.set(line, c"Adornee");
    s.int(0);
    s.set(line, c"ZIndex");
    s.num(0.05 * s.number(s.field(state, c"scale")));
    s.set(line, c"Radius");
    parent(s, line, s.field(state, c"root"));
    s.dup(line);
    s.set(state, c"line");
}

fn link_color(s: S, first: c_int, target: c_int) -> [u8; 3] {
    if s.kind(target) == T_NIL || same(s, first, target) {
        return [255, 0, 0];
    }
    if !is_a(s, target, "BasePart") {
        return BLUE;
    }
    let base = s.top();
    let anchored = |part| unsafe { (api().toboolean)(s.0, s.field(part, c"Anchored")) != 0 };
    let connected = same(
        s,
        s.field(first, c"AssemblyRootPart"),
        s.field(target, c"AssemblyRootPart"),
    ) || anchored(first) && anchored(target);
    s.truncate(base);
    if connected { [108, 107, 107] } else { BLUE }
}

pub(super) fn preview(s: S, state: c_int, hit: c_int) -> bool {
    let highlight = s.field(state, c"highlight");
    let prev = s.field(highlight, c"Adornee");
    let changed = !same(s, hit, prev);
    if changed {
        s.dup(hit);
        s.set(highlight, c"Adornee");
        push_with(s, 0, &Value::Bool(s.kind(hit) != T_NIL));
        s.set(highlight, c"Enabled");
    }
    let first = s.field(state, c"first");
    if s.kind(first) == T_NIL {
        return changed;
    }
    let line = s.field(state, c"line");
    // _updateAttachment assigns the new hover after evaluating the link color.
    color(s, line, c"Color3", link_color(s, first, prev));
    if s.kind(hit) != T_NIL {
        let from = s.field(first, c"Position");
        let to = hit + 1;
        let xyz = |i| read_vec3(s, i, [c"X", c"Y", c"Z"]);
        let d = xyz(from)
            .into_iter()
            .zip(xyz(to))
            .map(|(a, b)| (a - b) * (a - b))
            .sum::<f32>()
            .sqrt();
        let facing = s.call_global(c"CFrame", c"lookAt", 1, |s| {
            s.dup(from);
            s.dup(to);
            2
        });
        let shift = s.call_global(c"CFrame", c"new", 1, |s| {
            s.num(0.);
            s.num(0.);
            s.num(-0.5 * f64::from(d));
            3
        });
        s.method(facing, c"ToWorldSpace", 1, |s| {
            s.dup(shift);
            1
        });
        s.set(line, c"CFrame");
        s.num(f64::from(d));
        s.set(line, c"Height");
    }
    true
}
