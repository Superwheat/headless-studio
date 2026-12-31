//! InputVisualizer #17–25 and KeyBarTile, 7511587.
use super::*;

fn icon(key: &str, text: &str) -> Option<(&'static str, f64)> {
    Some(match key {
        "Backspace" => ("backspace", 45.),
        "Return" => ("return", 45.),
        "LeftShift" | "RightShift" => ("shift", 45.),
        "Tab" => ("tab", 45.),
        _ => match text {
            "'" => ("apostrophe", 45.),
            "," => ("comma", 45.),
            "`" => ("graveaccent", 45.),
            "." => ("period", 45.),
            " " => ("spacebar", 45.),
            _ => match key {
                "DPadLeft" => ("dpadLeft", 30.),
                "DPadRight" => ("dpadRight", 30.),
                "DPadUp" => ("dpadUp", 30.),
                "DPadDown" => ("dpadDown", 30.),
                "ButtonX" => ("xboxX", 28.),
                "ButtonY" => ("xboxY", 28.),
                "ButtonA" => ("xboxA", 28.),
                "ButtonB" => ("xboxB", 28.),
                "ButtonSelect" => ("xboxmenu", 28.),
                "ButtonL1" => ("xboxLS", 28.),
                "ButtonR1" => ("xboxRS", 28.),
                _ => return None,
            },
        },
    })
}

fn layout(s: S, frame: c_int, direction: &CStr) {
    s.int(1);
    s.set(frame, c"BackgroundTransparency");
    let list = child(s, frame, "UIListLayout");
    enumeration(s, list, c"FillDirection", c"FillDirection", direction);
    enumeration(
        s,
        list,
        c"VerticalAlignment",
        c"VerticalAlignment",
        c"Bottom",
    );
    enumeration(s, list, c"SortOrder", c"SortOrder", c"LayoutOrder");
    pair(s, list, c"Padding", c"UDim", c"new", 0., 2.);
    s.truncate(frame);
}

pub(super) fn mount(s: S, state: c_int, gui: c_int) {
    table(s);
    s.set(state, c"rows");
    let bar = child(s, gui, "Frame");
    layout(s, bar, c"Vertical");
    offset(s, bar, c"Size", 200., 100.);
    pair(s, bar, c"Position", c"UDim2", c"fromScale", 0., 1.);
    pair(s, bar, c"AnchorPoint", c"Vector2", c"new", 0., 1.);
    s.set(state, c"bar");
    s.truncate(gui);
}

fn row(s: S, state: c_int) -> (c_int, i64) {
    let current = s.field(state, c"current");
    if s.kind(current) != T_NIL {
        let n = s.number(s.field(current, c"count")) as i64;
        if n < 6 && s.kind(s.field(s.field(current, c"frame"), c"Parent")) != T_NIL {
            s.truncate(current);
            return (current, n + 1);
        }
    }
    s.truncate(state);
    let data = table(s);
    s.dup(data);
    s.set(state, c"current");
    let frame = child(s, s.field(state, c"bar"), "Frame");
    layout(s, frame, c"Horizontal");
    offset(s, frame, c"Size", 50., 0.);
    let order = s.number(s.field(state, c"order")) + 1.;
    s.num(order);
    s.set(state, c"order");
    s.num(order);
    s.set(frame, c"LayoutOrder");
    s.dup(frame);
    s.set(data, c"frame");
    let rows = s.field(state, c"rows");
    s.dup(frame);
    s.dup(data);
    unsafe { (api().rawset)(s.0, rows) };
    s.truncate(data);
    (data, 1)
}

pub(super) fn press(s: S, state: c_int) {
    let code = s.field(1, c"KeyCode");
    let key = name(s, code);
    if matches!(key.as_str(), "Thumbstick1" | "Thumbstick2") {
        return;
    }
    let text = s
        .text(s.method(
            s.service(c"UserInputService"),
            c"GetStringForKeyCode",
            1,
            |s| {
                s.dup(code);
                1
            },
        ))
        .unwrap_or_default();
    s.truncate(state);
    let (row, index) = row(s, state);
    s.int(index);
    s.set(row, c"count");
    s.num(0.);
    s.set(row, c"age");
    let tile = child(s, s.field(row, c"frame"), "Frame");
    offset(s, tile, c"Size", 0., 50.);
    color(s, tile, c"BackgroundColor3", [0, 0, 0]);
    s.int(1);
    s.set(tile, c"BackgroundTransparency");
    s.int(index);
    s.set(tile, c"LayoutOrder");
    let corner = child(s, tile, "UICorner");
    pair(s, corner, c"CornerRadius", c"UDim", c"new", 0., 8.);
    s.truncate(tile);
    s.int(index);
    let data = table(s);
    s.dup(tile);
    s.set(data, c"tile");
    s.int(1);
    s.set(data, c"fade");
    let (label, transparency) = if let Some((file, size)) = icon(&key, &text) {
        let label = image(
            s,
            tile,
            &format!("rbxasset://textures/ui/Controls/{file}.png"),
            size,
        );
        pair(s, label, c"Position", c"UDim2", c"fromScale", 0.5, 0.5);
        (label, c"ImageTransparency")
    } else {
        let label = child(s, tile, "TextLabel");
        let text = match key.as_str() {
            "LeftControl" | "RightControl" => "Ctrl",
            "LeftAlt" | "RightAlt" => "Alt",
            k if text.is_empty()
                || k.strip_prefix('F')
                    .and_then(|n| n.parse::<u8>().ok())
                    .is_some_and(|n| (1..=12).contains(&n)) =>
            {
                k
            }
            _ => &text,
        };
        s.str(text);
        s.set(label, c"Text");
        s.int(1);
        s.set(label, c"BackgroundTransparency");
        pair(s, label, c"Size", c"UDim2", c"fromScale", 1., 1.);
        enumeration(s, label, c"Font", c"Font", c"SourceSansBold");
        color(s, label, c"TextColor3", [1, 1, 1]);
        unsafe { (api().pushboolean)(s.0, 1) };
        s.set(label, c"TextScaled");
        let constraint = child(s, label, "UITextSizeConstraint");
        s.int(25);
        s.set(constraint, c"MaxTextSize");
        s.int(5);
        s.set(constraint, c"MinTextSize");
        (label, c"TextTransparency")
    };
    s.int(1);
    s.set(label, transparency);
    s.dup(label);
    s.set(data, transparency);
    s.truncate(data);
    unsafe { (api().rawset)(s.0, row) };
}

pub(super) fn step(s: S, state: c_int) {
    let dt = s.number(1);
    let elapsed = s.number(s.field(state, c"elapsed")) + dt;
    let check = elapsed >= 0.5;
    s.num(if check { 0. } else { elapsed });
    s.set(state, c"elapsed");
    let rows = s.field(state, c"rows");
    nil(s);
    while unsafe { (api().next)(s.0, rows) } != 0 {
        let row = s.top();
        let frame = row - 1;
        let age = s.number(s.field(row, c"age")) + dt;
        s.num(age);
        s.set(row, c"age");
        if check && age > 1.5 {
            s.int(1);
            s.set(row, c"fading");
        }
        let fading = s.kind(s.field(row, c"fading")) != T_NIL;
        let count = s.number(s.field(row, c"count")) as c_int;
        s.truncate(row);
        let height = spring(s, row, c"height", c"vh", 2.5, 50.);
        offset(s, frame, c"Size", 50., height);
        for i in 1..=count {
            unsafe { (api().rawgeti)(s.0, row, i) };
            let data = s.top();
            let tile = s.field(data, c"tile");
            let width = spring(s, data, c"width", c"vw", 2.5, 50.);
            let (hz, goal) = if fading { (2., 1.) } else { (2.5, 0.) };
            let fade = spring(s, data, c"fade", c"vf", hz, goal);
            if i == 1 && fading && fade == 1. {
                s.method(frame, c"Destroy", 0, |_| 0);
                s.dup(frame);
                nil(s);
                unsafe { (api().rawset)(s.0, rows) };
                break;
            }
            offset(s, tile, c"Size", width, 50.);
            s.num(1. - (1. - fade) * 0.6);
            s.set(tile, c"BackgroundTransparency");
            for field in [c"ImageTransparency", c"TextTransparency"] {
                let label = s.field(data, field);
                if s.kind(label) != T_NIL {
                    s.num(fade);
                    s.set(label, field);
                    break;
                }
            }
            s.truncate(row);
        }
        s.truncate(frame);
    }
    s.truncate(state);
}
