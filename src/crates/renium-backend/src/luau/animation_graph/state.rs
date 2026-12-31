//! NativeConnectionUtils._onStateMachineStateConnected and StateMachineTransitionNaming.
use super::*;

fn point(s: S, state: c_int) -> Option<[f64; 2]> {
    let config = find(s, state, "Configuration");
    if s.kind(config) == T_NIL {
        return None;
    }
    let pos = attribute(s, config, "AnimGraph_Position");
    s.global(c"typeof");
    s.dup(pos);
    unsafe { (api().call)(s.0, 1, 1) };
    (s.text(-1).as_deref() == Some("Vector2"))
        .then(|| [s.number(s.field(pos, c"X")), s.number(s.field(pos, c"Y"))])
}

pub(super) fn changed(s: S, node: c_int, state: c_int, connected: bool) {
    s.truncate(state);
    if name(s, s.field(node, c"NodeType")) != "StateMachineNode"
        || !emulation::plugin_flag(s.0, "AnimGraphUI_PoseStateMachineNode")
    {
        return;
    }
    let place = connected && point(s, state).is_none();
    s.truncate(state);
    let same = |other| unsafe { (api().topointer)(s.0, state) == (api().topointer)(s.0, other) };
    let mut occupied = HashSet::new();
    each(s, s.method(node, c"GetChildren", 1, |_| 0), |child| {
        if is_a(s, child, "StateMachineTransitionDefinition") {
            let from = s.field(child, c"From");
            let to = s.field(child, c"To");
            if s.kind(to) != T_NIL && (same(from) || same(to)) {
                let src = if s.kind(from) == T_NIL {
                    "Any".into()
                } else {
                    name(s, from)
                };
                s.str(&format!("{src}_to_{}", name(s, to)));
                s.set(child, c"Name");
            }
        } else if place
            && !same(child)
            && is_a(s, child, "ObjectValue")
            && let Some([x, y]) = point(s, child)
            && x == -y
            && x >= 0.
            && x % 20. == 0.
        {
            occupied.insert(x as usize);
        }
    });
    if place {
        // First available (0, 0), (20, -20), ... in a single pass over siblings.
        let mut x = 0;
        while occupied.contains(&x) {
            x += 20;
        }
        position(s, state, [x as f32, -(x as f32)]);
    }
}
