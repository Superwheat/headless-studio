//! NativeGraphContext groups graph edits and default input creation in one recording.
use super::*;
use avatar::{each, find, is_a, name, named, parent};
use renium_ipc::GraphChange;
use serde_json::{Value as Json, json};

mod state;

fn attribute(s: S, item: c_int, key: &str) -> c_int {
    s.method(item, c"GetAttribute", 1, |s| {
        s.str(key);
        1
    })
}

fn input_names(s: S, provider: c_int, item: c_int, dynamic: bool) -> HashSet<String> {
    let top = s.top();
    let info = s.method(provider, c"GetAnimationNodeDefinition", 1, |s| {
        s.field(item, c"NodeType");
        1
    });
    let pins = s.field(info, c"Inputs");
    let mut names = HashSet::new();
    if s.kind(pins) == T_TABLE {
        each(s, pins, |pin| {
            if (s.number(s.field(pin, c"InputFlags")) as u32 & 1 != 0) == dynamic {
                names.insert(s.text(s.field(pin, c"InputName")).unwrap_or_default());
            }
        });
    }
    s.truncate(top);
    names
}

// graphState reports the definition's input templates. NativeInputPinUtils keeps fixed
// inputs and expands dynamic ones from the instance in GetOrderedInputPinNames order.
pub(super) fn ordered_inputs(l: L, data: &mut String) {
    if !data.contains("\"nodes\"") {
        return;
    }
    let Ok(mut graph) = serde_json::from_str::<Json>(data) else {
        return;
    };
    if graph["kind"] != "graph" || graph["machine"].is_number() {
        return;
    }
    let Some(nodes) = graph["nodes"].as_array_mut().filter(|v| !v.is_empty()) else {
        return;
    };
    let input_ids = emulation::plugin_flag(l, "AnimGraphUIInputIds2");
    let mut composite_limit = 16;
    if data.contains("\"CompositeNode\"") {
        let _ = run(l, |t| {
            let s = S(t);
            composite_limit = s.number(s.method(s.global(c"game"), c"GetFastInt", 1, |s| {
                s.str("AnimGraphMaxCompositeInputs");
                1
            })) as usize;
        });
    }
    let result = run(l, |t| {
        let s = S(t);
        let objs = s.field(REGISTRY, c"renium.objs");
        let provider = s.service(c"AnimationClipProvider");
        let mut templates = HashMap::new();
        for node in nodes.iter_mut() {
            s.truncate(provider);
            let Some(id) = node["id"].as_u64() else {
                continue;
            };
            let item = instance_with(s, objs, id);
            let config = find(s, item, "Configuration");
            if s.kind(config) != T_NIL {
                let z = attribute(s, config, "AnimGraph_ZIndex");
                node["z"] = json!(s.number(z) as i64);
            }
            s.truncate(item);
            let Some(kind) = node["kind"].as_str() else {
                continue;
            };
            if kind == "Parameter" {
                continue;
            }
            let dynamic = templates
                .entry(kind.to_owned())
                .or_insert_with(|| input_names(s, provider, item, true));
            if dynamic.is_empty() && !matches!(kind, "StateMachineNode" | "Blend1DNode") {
                continue;
            }
            let limit = match kind {
                "StateMachineNode" if !input_ids => 0,
                "CompositeNode" => composite_limit.saturating_sub(1),
                _ => usize::MAX,
            };
            s.truncate(item);
            let Some(list) = node["inputs"].as_array_mut() else {
                continue;
            };
            list.retain(|pin| {
                pin["name"]
                    .as_str()
                    .is_some_and(|key| !dynamic.contains(key))
            });
            let fixed = list.len();
            each(
                s,
                s.method(item, c"GetOrderedInputPinNames", 1, |_| 0),
                |key| {
                    let Some(key) = s.text(key) else { return };
                    if list[..fixed].iter().any(|pin| pin["name"] == key) {
                        return;
                    }
                    let wire = find(s, item, &key);
                    let mut pin = json!({"name":key,"dynamic":true});
                    if is_a(s, wire, "ObjectValue") {
                        if input_ids {
                            pin["wire"] = json!(id_of(s, wire));
                        }
                        let output = s.field(wire, c"Value");
                        if s.kind(output) != T_NIL {
                            pin["source"] = json!(id_of(s, output));
                        }
                    }
                    list.push(pin);
                },
            );
            // InputPanel.NextInput has no binding until a wire lands on it.
            if list.len() - fixed < limit {
                list.push(json!({"name":"<New Input>", "append":true}));
            }
        }
    });
    if result.is_ok() {
        nodes.sort_by_key(|n| n["z"].as_i64().unwrap_or_default());
        *data = graph.to_string();
    }
}

fn position(s: S, node: c_int, point: [f32; 2]) -> c_int {
    let mut config = find(s, node, "Configuration");
    if s.kind(config) == T_NIL {
        config = named(s, "Configuration", "Configuration");
        parent(s, config, node);
    }
    let pos = s.call_global(c"Vector2", c"new", 1, |s| {
        s.num(point[0].into());
        s.num(point[1].into());
        2
    });
    s.method(config, c"SetAttribute", 0, |s| {
        s.str("AnimGraph_Position");
        s.dup(pos);
        2
    });
    s.truncate(config);
    config
}

fn guid(s: S) -> c_int {
    s.method(s.service(c"HttpService"), c"GenerateGUID", 1, |s| {
        unsafe { (api().pushboolean)(s.0, 0) };
        1
    })
}

fn input_wire(s: S, node: c_int, key: &str) -> c_int {
    let mut wire = find(s, node, key);
    if s.kind(wire) == T_NIL {
        wire = named(s, "ObjectValue", key);
        parent(s, wire, node);
    } else if !is_a(s, wire, "ObjectValue") {
        raise(s, "Input name already in use");
    } else if s
        .text(attribute(s, wire, "InputId"))
        .is_some_and(|id| !id.is_empty())
    {
        s.truncate(wire);
        return wire;
    }
    let id = guid(s);
    s.method(wire, c"SetAttribute", 0, |s| {
        s.str("InputId");
        s.dup(id);
        2
    });
    s.truncate(wire);
    wire
}

fn seed_inputs(s: S, node: c_int, kind: &str) {
    match kind {
        "Blend1DNode" => {
            let names = s.method(node, c"GetOrderedInputPinNames", 1, |_| 0);
            for (i, key) in ["A", "B"].into_iter().enumerate() {
                let wire = input_wire(s, node, key);
                s.int(i as i64 + 1);
                s.str(key);
                unsafe { (api().rawset)(s.0, names) };
                s.method(wire, c"SetAttribute", 0, |s| {
                    s.str("Position");
                    s.num(i as f64);
                    2
                });
                s.truncate(names);
            }
            s.method(node, c"SetOrderedInputPinNames", 0, |s| {
                s.dup(names);
                1
            });
        }
        "StateMachineNode" => {
            // StateMachineData.getDefault. Synthetic states are never ordered inputs.
            for (key, flag, y) in [
                ("(Entry)", "RBX_IsStart", -10.),
                ("(Any)", "RBX_IsAny", -110.),
            ] {
                let state = named(s, "ObjectValue", key);
                position(s, state, [-300., y]);
                s.method(state, c"SetAttribute", 0, |s| {
                    s.str(flag);
                    unsafe { (api().pushboolean)(s.0, 1) };
                    2
                });
                parent(s, state, node);
                s.truncate(node);
            }
        }
        _ => {}
    }
}

fn unique_name(base: &str, names: &HashSet<String>) -> String {
    let mut key = base.to_owned();
    for i in 1.. {
        if !names.contains(&key) {
            break;
        }
        key = format!("{base}{i}");
    }
    key
}

fn append_input(s: S, input: c_int, output: c_int) {
    let config = find(s, output, "Configuration");
    let display = if s.kind(config) != T_NIL {
        s.text(attribute(s, config, "AnimGraph_DisplayName"))
    } else {
        None
    };
    // NativeConnectionUtils strips Node%d*$ only when there is no display name.
    let source = name(s, output);
    let base = display.as_deref().unwrap_or_else(|| {
        source
            .trim_end_matches(|c: char| c.is_ascii_digit())
            .strip_suffix("Node")
            .unwrap_or(&source)
    });
    s.truncate(output);
    let wire = ordered_wire(s, input, None, base);
    s.dup(output);
    s.set(wire, c"Value");
    state::changed(s, input, wire, true);
}

// NativeInputPinUtils.renameInputPin excludes the old slot before resolving collisions.
fn ordered_wire(s: S, input: c_int, existing: Option<c_int>, base: &str) -> c_int {
    let top = s.top();
    let mut taken = input_names(s, s.service(c"AnimationClipProvider"), input, false);
    s.truncate(top);
    let old = existing.map(|wire| name(s, wire));
    if old.as_ref().is_some_and(|key| taken.contains(key)) {
        raise(s, "Cannot rename a fixed input");
    }
    let order = s.method(input, c"GetOrderedInputPinNames", 1, |_| 0);
    let mut slot = None;
    let mut next = 1;
    each(s, order, |key| {
        if let Some(key) = s.text(key) {
            if old.as_ref() == Some(&key) {
                slot = Some(next);
            } else {
                taken.insert(key);
            }
        }
        next += 1;
    });
    if existing.is_some() && slot.is_none() {
        raise(s, "Animation input no longer exists");
    }
    let mut base = base;
    if existing.is_some() && taken.contains(base) {
        let stripped = base
            .trim_end_matches(|c: char| c.is_ascii_digit())
            .trim_end_matches(|c| matches!(c, ' ' | '\t'..='\r'));
        if !stripped.is_empty() {
            base = stripped;
        }
    }
    let key = unique_name(base, &taken);
    let wire = existing.unwrap_or_else(|| input_wire(s, input, &key));
    s.int(slot.unwrap_or(next));
    s.str(&key);
    unsafe { (api().rawset)(s.0, order) };
    s.method(input, c"SetOrderedInputPinNames", 0, |s| {
        s.dup(order);
        1
    });
    if existing.is_some() {
        s.str(&key);
        s.set(wire, c"Name");
    }
    wire
}

// Rewrite only ordered dynamic slots, leaving fixed pins and wire IDs intact.
fn order_inputs(s: S, input: c_int, pins: &[String], delete: Option<&str>) {
    let fixed = input_names(s, s.service(c"AnimationClipProvider"), input, false);
    let order = s.method(input, c"GetOrderedInputPinNames", 1, |_| 0);
    let mut remaining: HashSet<_> = pins.iter().map(String::as_str).collect();
    let mut slot = None;
    let mut next = pins.iter();
    let mut i = 0;
    each(s, order, |key| {
        i += 1;
        let key = s.text(key).unwrap_or_default();
        if fixed.contains(&key) {
            return;
        }
        if let Some(pin) = delete {
            if key == pin {
                slot = Some(i);
            }
        } else if remaining.remove(key.as_str()) {
            s.int(i);
            s.str(next.next().unwrap());
            unsafe { (api().rawset)(s.0, order) };
        } else {
            raise(s, "Animation inputs changed");
        }
    });
    if let Some(pin) = delete {
        let wire = find(s, input, pin);
        let Some(index) = slot.filter(|_| is_a(s, wire, "ObjectValue")) else {
            raise(s, "Animation input no longer exists");
        };
        s.call_global(c"table", c"remove", 0, |s| {
            s.dup(order);
            s.int(index);
            2
        });
        for field in [c"Value", c"Parent"] {
            unsafe { (api().pushnil)(s.0) };
            s.set(wire, field);
        }
    } else if next.len() != 0 {
        raise(s, "Animation inputs changed");
    }
    s.method(input, c"SetOrderedInputPinNames", 0, |s| {
        s.dup(order);
        1
    });
}

fn insert(s: S, objs: c_int, root: c_int, kind: &str, point: [f32; 2]) {
    let mut names = HashSet::new();
    let mut z = 0f64;
    each(s, s.method(root, c"GetChildren", 1, |_| 0), |child| {
        names.insert(name(s, child));
        let config = find(s, child, "Configuration");
        if s.kind(config) != T_NIL {
            let value = attribute(s, config, "AnimGraph_ZIndex");
            z = z.max(s.number(value));
        }
    });
    let unique = unique_name(kind, &names);
    s.truncate(root);
    let node = named(s, "AnimationNodeDefinition", &unique);
    let types = s.field(s.global(c"Enum"), c"AnimationNodeType");
    let ty = with_cstr(kind, |key| s.field(types, key));
    s.dup(ty);
    s.set(node, c"NodeType");
    let provider = s.service(c"AnimationClipProvider");
    let info = s.method(provider, c"GetAnimationNodeDefinition", 1, |s| {
        s.dup(ty);
        1
    });
    let props = s.field(info, c"Properties");
    if s.kind(props) == T_TABLE {
        each(s, props, |prop| {
            s.method(node, c"SetAttribute", 0, |s| {
                s.field(prop, c"Name");
                s.field(prop, c"Default");
                2
            });
        });
    }
    s.truncate(node);
    if s.text(s.field(node, c"NodeId")).as_deref() == Some("") {
        guid(s);
        s.set(node, c"NodeId");
    }
    s.truncate(node);
    let config = position(s, node, point);
    s.method(config, c"SetAttribute", 0, |s| {
        s.str("AnimGraph_ZIndex");
        s.num(z + 1.);
        2
    });
    s.truncate(node);
    seed_inputs(s, node, kind);
    s.truncate(node);
    parent(s, node, root);
    set_selection(s, objs, &[id_of(s, node)]);
}

pub(super) fn apply(s: S, objs: c_int, graph: u64, changes: &[GraphChange]) {
    let root = instance_with(s, objs, graph);
    if !is_a(s, root, "AnimationGraphDefinition") {
        raise(s, "Expected an animation graph");
    }
    let resolve = |id| {
        let node = instance_with(s, objs, id);
        let owner = s.field(node, c"Parent");
        if s.kind(owner) == T_NIL
            || (id_of(s, owner) != graph
                && !(is_a(s, node, "Folder")
                    && is_a(s, owner, "Folder")
                    && unsafe {
                        (api().toboolean)(s.0, attribute(s, owner, "RBX_IsParameterDefinition"))
                            != 0
                    }
                    && s.kind(s.field(owner, c"Parent")) != T_NIL
                    && id_of(s, s.top()) == graph))
        {
            raise(s, "Node no longer belongs to this animation graph");
        }
        s.truncate(node);
        node
    };
    for change in changes {
        s.truncate(root);
        match change {
            GraphChange::Insert { kind, point } => insert(s, objs, root, kind, *point),
            GraphChange::AppendInput { node, source } => {
                if node == source {
                    raise(s, "Cannot connect a node to itself");
                }
                append_input(s, resolve(*node), resolve(*source));
            }
            GraphChange::DeleteInput { node, pin } => {
                let input = resolve(*node);
                let wire = find(s, input, pin);
                if is_a(s, wire, "ObjectValue") {
                    let id = id_of(s, wire);
                    each(s, s.method(root, c"GetDescendants", 1, |_| 0), |hint| {
                        if is_a(s, hint, "ObjectValue")
                            && name(s, hint).starts_with("connectionHint_")
                            && s.kind(s.field(hint, c"Value")) != T_NIL
                            && id_of(s, s.top()) == id
                        {
                            unsafe { (api().pushnil)(s.0) };
                            s.set(hint, c"Parent");
                        }
                    });
                }
                order_inputs(s, input, &[], Some(pin));
            }
            GraphChange::ReorderInputs { node, pins } => {
                order_inputs(s, resolve(*node), pins, None);
            }
            GraphChange::RenameInput { node, wire, name } => {
                let input = resolve(*node);
                let wire = instance_with(s, objs, *wire);
                let owner = s.field(wire, c"Parent");
                if s.kind(owner) == T_NIL
                    || id_of(s, owner) != *node
                    || !is_a(s, wire, "ObjectValue")
                {
                    raise(s, "Input no longer belongs to this animation node");
                }
                ordered_wire(s, input, Some(wire), name);
                state::changed(s, input, wire, false);
            }
            GraphChange::Position { node, point } => {
                position(s, resolve(*node), *point);
            }
            GraphChange::BindParameter {
                node,
                key,
                source,
                hint,
            } => {
                let target = instance_with(s, objs, *node);
                if is_a(s, target, "ObjectValue") {
                    let owner = s.field(target, c"Parent");
                    if s.kind(owner) == T_NIL || !is_a(s, owner, "AnimationNodeDefinition") {
                        raise(s, "Input no longer belongs to an animation node");
                    }
                    resolve(id_of(s, owner));
                } else {
                    resolve(*node);
                }
                let parameter = source.map(&resolve);
                let binding = parameter.map(|item| {
                    let owner = s.field(item, c"Parent");
                    let definition = if is_a(s, owner, "Folder") {
                        owner
                    } else {
                        item
                    };
                    s.text(attribute(s, definition, "AnimGraph_BindingName"))
                        .unwrap_or_else(|| raise(s, "Expected a graph parameter"))
                });
                let hint_name = format!("connectionHint_{key}");
                let wire = if let Some(id) = hint {
                    let w = instance_with(s, objs, *id);
                    if !is_a(s, w, "ObjectValue")
                        || name(s, w) != hint_name
                        || s.kind(s.field(w, c"Value")) == T_NIL
                        || id_of(s, s.top()) != *node
                    {
                        raise(s, "Parameter connection changed");
                    }
                    w
                } else if parameter.is_some() {
                    let w = named(s, "ObjectValue", &hint_name);
                    s.dup(target);
                    s.set(w, c"Value");
                    w
                } else {
                    continue;
                };
                if let Some(item) = parameter {
                    parent(s, wire, item);
                } else {
                    unsafe { (api().pushnil)(s.0) };
                    s.set(wire, c"Parent");
                }
                s.method(target, c"SetAttribute", 0, |s| {
                    s.str(key);
                    if let Some(binding) = binding {
                        s.str(&format!("param::{binding}"));
                    } else {
                        unsafe { (api().pushnil)(s.0) };
                    }
                    2
                });
            }
            GraphChange::Wire { node, pin, source } => {
                let input = resolve(*node);
                if let Some(id) = source {
                    if id == node {
                        raise(s, "Cannot connect a node to itself");
                    }
                    let output = resolve(*id);
                    let wire = input_wire(s, input, pin);
                    s.dup(output);
                    s.set(wire, c"Value");
                    state::changed(s, input, wire, true);
                } else {
                    // _removeConnectionBinding retains the input's order, ID and attributes.
                    let wire = find(s, input, pin);
                    if !is_a(s, wire, "ObjectValue") {
                        continue;
                    }
                    push_with(s, objs, &Value::Nil);
                    s.set(wire, c"Value");
                }
            }
        }
    }
    s.truncate(root);
    let time = s.call_global(c"os", c"time", 1, |_| 0);
    s.method(root, c"SetAttribute", 0, |s| {
        s.str("RBX_GraphTimestamp");
        s.dup(time);
        2
    });
}
