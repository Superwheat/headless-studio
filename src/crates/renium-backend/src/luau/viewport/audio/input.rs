//! BillboardInput uses the focused GUI tree for wheel priority. Only the Play
//! client listens for click-away, where either processed edge cancels the gesture.
use super::*;

pub(super) const SIGNALS: [&CStr; 2] = [c"InputBegan", c"InputEnded"];

// BillboardInput.isScrollableGuiAtPoint. The native panel and wheel blocker
// aren't in CoreGui, so no descendants of our own overlay need excluding.
pub(in crate::luau) fn scrollable_at(l: L, [x, y]: [f32; 2]) -> Result<bool, String> {
    let mut found = false;
    run(l, |t| {
        let s = S(t);
        let inset = s.method(s.service(c"GuiService"), c"GetGuiInset", 1, |_| 0);
        let x = x - s.number(s.field(inset, c"X")) as f32;
        let y = y - s.number(s.field(inset, c"Y")) as f32;
        let scrollable = |root| {
            let mut matched = false;
            let hits = s.method(root, c"GetGuiObjectsAtPosition", 1, |s| {
                s.num(x as f64);
                s.num(y as f64);
                2
            });
            avatar::each(s, hits, |item| {
                matched =
                    matched || is(s, item, "ScrollingFrame") && flag(s, item, c"ScrollingEnabled");
            });
            s.pop(1);
            matched
        };
        found = scrollable(s.service(c"CoreGui"));
        if !found {
            let player = s.field(s.service(c"Players"), c"LocalPlayer");
            if s.kind(player) != T_NIL {
                let gui = avatar::by_class(s, player, "PlayerGui");
                found = s.kind(gui) != T_NIL && scrollable(gui);
            }
        }
    })?;
    Ok(found)
}

// BillboardInput.deselectBillboard must also see ancestors outside the
// Explorer's loaded pages. Keep the order of the rest of the selection.
pub(in crate::luau) fn deselect_audio(l: L, targets: &[InstanceId]) -> Result<(), String> {
    run(l, |t| {
        let s = S(t);
        let objs = s.field(REGISTRY, c"renium.objs");
        let items = s.method(s.service(c"Selection"), c"Get", 1, |_| 0);
        let mut keep = Vec::new();
        avatar::each(s, items, |selected| {
            let id = id_of(s, selected);
            let covered = targets.iter().any(|&target| {
                if target == id {
                    return true;
                }
                s.truncate(selected);
                let child = instance_with(s, objs, target);
                let result = s.method(child, c"IsDescendantOf", 1, |s| {
                    s.dup(selected);
                    1
                });
                unsafe { (api().toboolean)(t, result) != 0 }
            });
            if !covered {
                keep.push(id);
            }
        });
        set_selection(s, objs, &keep);
    })
}

pub(super) fn listen(s: S, state: c_int) {
    let input = s.service(c"UserInputService");
    for (signal, callback) in SIGNALS.into_iter().zip([press as CFn, release]) {
        connect(s, input, signal, callback);
        s.set(state, signal);
        s.truncate(input);
    }
}

fn modified(s: S) -> bool {
    let input = s.service(c"UserInputService");
    let keys = s.field(s.global(c"Enum"), c"KeyCode");
    for key in [
        c"LeftShift",
        c"RightShift",
        c"LeftControl",
        c"RightControl",
        c"LeftSuper",
        c"RightSuper",
    ] {
        let down = s.method(input, c"IsKeyDown", 1, |s| {
            s.field(keys, key);
            1
        });
        if unsafe { (api().toboolean)(s.0, down) != 0 } {
            return true;
        }
        s.pop(1);
    }
    false
}

fn has_billboard(s: S, state: c_int, selected: c_int) -> bool {
    let linked = flag(s, state, c"positionType");
    let sources = s.field(state, c"sources");
    unsafe { (api().pushnil)(s.0) };
    let item = s.top();
    while unsafe { (api().next)(s.0, sources) } != 0 {
        // Only a drawable, visible source has an assigned name.
        if s.kind(s.field(s.top(), c"name")) != T_NIL {
            let source = emission_source(
                s,
                item,
                s.field(item, c"Parent"),
                is(s, item, "AudioEmitter"),
                linked,
            );
            if contains(s, selected, item) || contains(s, selected, source) {
                return true;
            }
        }
        s.truncate(item);
    }
    false
}

unsafe extern "C-unwind" fn press(l: L) -> c_int {
    click_away(S(l), true)
}

unsafe extern "C-unwind" fn release(l: L) -> c_int {
    click_away(S(l), false)
}

fn click_away(s: S, pressed: bool) -> c_int {
    if !tracked(s.0) || bytes(s, s.field(s.field(1, c"UserInputType"), c"Name")) != b"MouseButton1"
    {
        return 0;
    }
    s.truncate(2);
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) == T_NIL {
        return 0;
    }
    let old = s.field(state, c"clickSelection");
    unsafe { (api().pushnil)(s.0) };
    s.set(state, c"clickSelection");
    if unsafe { (api().toboolean)(s.0, 2) != 0 } || !pressed && s.kind(old) == T_NIL {
        return 0;
    }
    let point = s.field(1, c"Position");
    let selection = s.service(c"Selection");
    let current = s.method(selection, c"Get", 1, |_| 0);
    let len = unsafe { (api().objlen)(s.0, current) };
    if len == 0 {
        return 0;
    }
    if pressed {
        if modified(s) {
            return 0;
        }
        s.truncate(current);
        index(s, current, false);
        if has_billboard(s, state, s.top()) {
            s.dup(point);
            s.set(state, c"clickPosition");
            s.dup(current);
            s.set(state, c"clickSelection");
        }
    } else if len == unsafe { (api().objlen)(s.0, old) } {
        let [x, y, _] = vector(s, point);
        let [a, b, _] = vector(s, s.field(state, c"clickPosition"));
        if (x - a).powi(2) + (y - b).powi(2) > 16. {
            return 0;
        }
        index(s, old, false);
        let set = s.top();
        for i in 1..=len {
            unsafe { (api().rawgeti)(s.0, current, i) };
            if !contains(s, set, s.top()) {
                return 0;
            }
            s.pop(1);
        }
        s.method(selection, c"Set", 0, |s| {
            unsafe { (api().createtable)(s.0, 0, 0) };
            1
        });
    }
    0
}
