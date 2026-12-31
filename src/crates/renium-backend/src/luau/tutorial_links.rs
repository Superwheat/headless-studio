//! TutorialLinks/Bin/main and Src/Links bind only direct children at document load.
//! Keep the set in the VM so dropping the document also drops its bindings.
use super::*;

fn children(s: S, parent: c_int, mut visit: impl FnMut(c_int)) {
    let list = s.method(parent, c"GetChildren", 1, |_| 0);
    for i in 1..=unsafe { (api().objlen)(s.0, list) } {
        unsafe { (api().rawgeti)(s.0, list, i) };
        visit(s.top());
        s.truncate(list);
    }
    s.pop(1);
}

fn link(s: S, button: c_int) -> c_int {
    s.method(button, c"GetAttribute", 1, |s| {
        s.str("TutorialLink");
        1
    })
}

// Src/Links.addLink captures the button, not its URL. Activated also covers
// input that does not go through the editor's mouse picking path.
unsafe extern "C-unwind" fn activated(l: L) -> c_int {
    let s = S(l);
    if let Some(path) = s.text(link(s, GLOBALS - 1)) {
        send(0, renium_ipc::Message::TutorialLink(&path));
    }
    0
}

pub(super) fn bind(l: L) {
    let result = run(l, |t| {
        let s = S(t);
        let mut bound = false;
        unsafe { (api().createtable)(t, 0, 0) };
        let buttons = s.top();
        children(s, s.service(c"StarterGui"), |gui| {
            if !avatar::is_a(s, gui, "BillboardGui") && !avatar::is_a(s, gui, "SurfaceGui") {
                return;
            }
            children(s, gui, |button| {
                if avatar::is_a(s, button, "TextButton")
                    && unsafe { (api().toboolean)(t, link(s, button)) } != 0
                {
                    s.method(s.field(button, c"Activated"), c"Connect", 0, |s| {
                        s.dup(button);
                        unsafe {
                            (api().pushcclosurek)(
                                t,
                                activated,
                                c"TutorialLink".as_ptr(),
                                1,
                                std::ptr::null(),
                            )
                        };
                        1
                    });
                    s.dup(button);
                    s.dup(gui);
                    unsafe { (api().rawset)(t, buttons) };
                    bound = true;
                }
            });
        });
        if bound {
            s.dup(buttons);
            s.set(REGISTRY, c"renium.links");
            send(0, renium_ipc::Message::TutorialLinks);
        }
    });
    if let Err(e) = result {
        line(format_args!("TutorialLinks: {e}"));
    }
}

// Editor picking does not fire Activated. Hold the pressed button in the document's
// table and read its current TutorialLink only on a matching release.
pub(super) fn consume(
    l: L,
    request: u64,
    point: [f32; 2],
    size: [f32; 2],
    phase: renium_ipc::TutorialPick,
) -> bool {
    use renium_ipc::TutorialPick::*;
    // A quick release may have been queued before a regular pick answered.
    // That press already did the raycast; never select the object again.
    let mut consumed = phase == Release;
    let mut path = None;
    let result = run(l, |t| {
        let s = S(t);
        let buttons = s.field(REGISTRY, c"renium.links");
        let pressed = s.field(buttons, c"pressed");
        unsafe { (api().pushnil)(t) };
        s.set(buttons, c"pressed");
        if phase == Release && s.kind(pressed) == T_NIL {
            return;
        }
        // As `handlers._point`.
        let whole = s.field(s.field(s.global(c"Enum"), c"ScreenInsets"), c"None");
        let area = s.method(s.service(c"GuiService"), c"GetInsetArea", 1, |s| {
            s.dup(whole);
            1
        });
        let min = s.field(area, c"Min");
        let [left, top] = [c"X", c"Y"].map(|k| s.number(s.field(min, k)));
        let [sx, sy] = [(c"Width", size[0]), (c"Height", size[1])]
            .map(|(k, n)| s.number(s.field(area, k)) / f64::from(n));
        s.truncate(pressed);
        let starter = s.service(c"StarterGui");
        let enabled = |object, name| unsafe { (api().toboolean)(t, s.field(object, name)) != 0 };
        let hit = |[x, y]: [f32; 2]| {
            let list = s.method(starter, c"GetGuiObjectsAtPosition", 1, |s| {
                s.num(left + f64::from(x) * sx);
                s.num(top + f64::from(y) * sy);
                2
            });
            for i in 1..=unsafe { (api().objlen)(t, list) } {
                unsafe { (api().rawgeti)(t, list, i) };
                let button = s.top();
                s.dup(button);
                unsafe { (api().rawget)(t, buttons) };
                let gui = s.top();
                if s.kind(gui) != T_NIL
                    && enabled(button, c"Active")
                    && enabled(button, c"Interactable")
                    && enabled(gui, c"Enabled")
                {
                    s.truncate(button);
                    return Some(button);
                }
                s.truncate(list);
            }
            None
        };
        let (button, up) = match phase {
            Press(_) => {
                if let Some(button) = hit(point) {
                    s.dup(button);
                    s.set(buttons, c"pressed");
                    consumed = true;
                }
                return;
            }
            Release => (pressed, point),
            Click { up, .. } => {
                let Some(button) = hit(point) else { return };
                consumed = true;
                (button, up)
            }
        };
        if hit(up).is_some_and(|other| unsafe {
            (api().topointer)(t, button) == (api().topointer)(t, other)
        }) {
            path = s.text(link(s, button));
        }
    });
    if let Err(e) = result {
        line(format_args!("TutorialLinks: {e}"));
    }
    if let Some(path) = path {
        send(request, renium_ipc::Message::TutorialLink(&path));
    }
    consumed
}
