//! DeveloperTools/Classes/{InspectorDebugInterface,BindableEventBridge,TargetApi}.
//! Only the inspector's fixed requests can cross these internal bridges.
use super::*;
use renium_ipc::emulation::{Inspect, InspectorTarget, RoactProfile};

const CHANNELS: [(&CStr, &CStr); 3] = [
    (c"StudioService", c"renium.inspector.studio"),
    (c"CoreGui", c"renium.inspector.core"),
    (c"ReplicatedStorage", c"renium.inspector.storage"),
];

// FieldWatcher.collect uses the field key as its table key. JSONEncode can
// discard dictionary entries next to numeric keys. Name and Path already
// carry those keys, so transmit the rows as a dense list, leaving the
// original tables intact for the other listeners on this bridge.
fn field_rows(s: S, rows: c_int, depth: u8) {
    unsafe { (api().createtable)(s.0, 0, 0) };
    if s.kind(rows) != T_TABLE {
        return;
    }
    let out = s.top();
    let mut index = 0;
    unsafe { (api().pushnil)(s.0) };
    while unsafe { (api().next)(s.0, rows) } != 0 {
        let row = s.top();
        if s.kind(row) == T_TABLE {
            index += 1;
            s.int(index);
            if depth == 0 {
                s.dup(row);
            } else {
                unsafe { (api().createtable)(s.0, 0, 4) };
                let copy = s.top();
                for key in [c"Name", c"Path", c"Summary"] {
                    s.field(row, key);
                    s.set(copy, key);
                }
                field_rows(s, s.field(row, c"Children"), depth - 1);
                s.set(copy, c"Children");
                s.truncate(copy);
            }
            unsafe { (api().rawset)(s.0, out) };
        }
        s.pop(1);
    }
}

unsafe extern "C-unwind" fn receive(l: L) -> c_int {
    let s = S(l);
    if s.kind(1) != T_TABLE {
        return 0;
    }
    let event = s.text(s.field(1, c"eventName"));
    if !matches!(
        event.as_deref(),
        Some(
            "ShowTargets"
                | "RoactInspector.ShowChildren"
                | "RoactInspector.ShowBranch"
                | "RoactInspector.ShowFields"
                | "RoactInspector.PickInstance"
                | "RoactInspector.ShowProfileData"
        )
    ) {
        return 0;
    }
    let Some(to) = s.text(s.field(1, c"toBridgeId")) else {
        return 0;
    };
    for (channel, (_, key)) in CHANNELS.iter().enumerate() {
        let link = s.field(REGISTRY, key);
        if s.kind(link) == T_TABLE && s.text(s.field(link, c"id")).as_ref() == Some(&to) {
            s.truncate(1);
            let mut source = 1;
            if event.as_deref() == Some("RoactInspector.ShowFields") {
                field_rows(s, s.field(1, c"fields"), 2);
                let fields = s.top();
                source = s.call_global(c"table", c"clone", 1, |s| {
                    s.dup(1);
                    1
                });
                s.dup(fields);
                s.set(source, c"fields");
            }
            let packet = s.method(s.service(c"HttpService"), c"JSONEncode", 1, |s| {
                s.dup(source);
                1
            });
            if let Some(json) = s.text(packet) {
                emit(0, Update::Inspector(channel as u8, json));
            }
            break;
        }
    }
    0
}

fn fire(
    s: S,
    link: c_int,
    name: &str,
    target: Option<&InspectorTarget>,
    path: Option<&str>,
    request: Option<&Inspect>,
) {
    // SAFETY: fresh packet on the active plugin thread.
    unsafe { (api().createtable)(s.0, 0, 5) };
    let packet = s.top();
    s.str(name);
    s.set(packet, c"eventName");
    s.field(link, c"id");
    s.set(packet, c"fromBridgeId");
    if let Some(target) = target {
        s.str(&target.bridge);
        s.set(packet, c"toBridgeId");
        s.str(&target.id);
        s.set(packet, c"toTargetId");
    }
    let decode = |key: &CStr, path: &str| {
        s.method(s.service(c"HttpService"), c"JSONDecode", 1, |s| {
            s.str(path);
            1
        });
        s.set(packet, key);
    };
    if let Some(path) = path {
        decode(c"path", path);
    }
    match request {
        Some(Inspect::Fields(_, _, index, path)) => {
            s.int((*index).into());
            s.set(packet, c"nodeIndex");
            decode(c"fieldPath", path);
        }
        Some(Inspect::Picking(_, on)) => {
            unsafe { (api().pushboolean)(s.0, i32::from(*on)) };
            s.set(packet, c"isPicking");
        }
        Some(Inspect::Profile(_, action)) => match action {
            RoactProfile::Record(on) => {
                unsafe { (api().pushboolean)(s.0, i32::from(*on)) };
                s.set(packet, c"isProfiling");
            }
            RoactProfile::Get { components, events } => {
                for (key, value) in [
                    (c"componentSliceStart", components[0]),
                    (c"componentSliceEnd", components[1]),
                    (c"eventSliceStart", events[0]),
                    (c"eventSliceEnd", events[1]),
                ] {
                    s.num(value);
                    s.set(packet, key);
                }
            }
            RoactProfile::Filter(on) => decode(
                c"filter",
                if *on {
                    r#"["Consumer","Provider","RoduxConnection"]"#
                } else {
                    "[]"
                },
            ),
            RoactProfile::Search(term) => {
                s.str(term);
                s.set(packet, c"searchTerm");
            }
            RoactProfile::Select(id) => {
                s.str(id);
                s.set(packet, c"instanceId");
            }
            RoactProfile::Sort {
                events,
                index,
                descending,
            } => {
                s.str(if *events {
                    "profileEvents"
                } else {
                    "profileComponents"
                });
                s.set(packet, c"tableName");
                s.int((*index).into());
                s.set(packet, c"index");
                let direction = s.field(s.global(c"Enum"), c"SortDirection");
                s.field(
                    direction,
                    if *descending {
                        c"Descending"
                    } else {
                        c"Ascending"
                    },
                );
                s.set(packet, c"order");
                s.truncate(packet);
            }
            RoactProfile::Clear => {}
        },
        _ => {}
    }
    s.method(s.field(link, c"event"), c"Fire", 0, |s| {
        s.dup(packet);
        1
    });
}

// One connection per service per VM. ReplicatedStorage is noCreate in
// InspectorDebugInterface: never put an inspector object in the place.
fn listen(s: S, service: &CStr, key: &CStr, enabled: bool) {
    let link = s.field(REGISTRY, key);
    if s.kind(link) == T_TABLE {
        s.method(s.field(link, c"connection"), c"Disconnect", 0, |_| 0);
        unsafe { (api().pushnil)(s.0) };
        s.set(REGISTRY, key);
    }
    if !enabled {
        return;
    }
    let parent = s.service(service);
    let mut event = find(s, parent, "DeveloperTools");
    if s.kind(event) == T_NIL && service != c"ReplicatedStorage" {
        event = new_instance(s, "BindableEvent");
        s.str("DeveloperTools");
        s.set(event, c"Name");
        s.dup(parent);
        s.set(event, c"Parent");
    }
    if s.kind(event) == T_NIL
        || s.text(s.field(event, c"ClassName")).as_deref() != Some("BindableEvent")
    {
        return;
    }
    // SAFETY: a VM-local table retains this bridge and its signal connection.
    unsafe { (api().createtable)(s.0, 0, 3) };
    let link = s.top();
    s.method(s.service(c"HttpService"), c"GenerateGUID", 1, |_| 0);
    s.set(link, c"id");
    s.dup(event);
    s.set(link, c"event");
    connect(s, event, c"Event", receive);
    s.set(link, c"connection");
    s.dup(link);
    s.set(REGISTRY, key);
    fire(s, link, "GetTargets", None, None, None);
}

// Util/traceSource. A service name can be followed by a plugin filename
// containing a dot. Keep that filename intact when walking the instance tree.
fn trace(s: S, path: &str, line: u32) {
    let warn = |message: String| {
        s.global(c"warn");
        s.str(&message);
        unsafe { (api().call)(s.0, 1, 0) };
    };
    let mut parts = path.split('.').peekable();
    let first = parts.next().unwrap();
    let mut key = first.to_ascii_lowercase();
    let builtin = key.contains("builtin");
    if builtin {
        key = "plugindebugservice".into();
    }
    let service = if builtin { "PluginDebugService" } else { first };
    let root = s.method(s.global(c"game"), c"FindService", 1, |s| {
        s.str(service);
        1
    });
    let missing = || {
        warn(format!(
            "Unable to find traceback. Does the path {path} exist in the explorer?"
        ))
    };
    let plugins = key.contains("plugindebugservice");
    let mut file = None;
    if builtin {
        let name = format!("{first}.rbxm");
        if s.kind(root) == T_NIL || s.kind(find(s, root, &name)) == T_NIL {
            return warn(format!(
                "Traceback unavailable: {name} is not in PluginDebugService"
            ));
        }
        file = Some(name);
        parts.next_if_eq(&"rbxm");
    } else if plugins && let Some(name) = parts.next() {
        file = Some(if parts.next_if_eq(&"rbxm").is_some() {
            format!("{name}.rbxm")
        } else {
            name.into()
        });
    }
    if plugins || key.contains("coregui") {
        let setting = if plugins {
            c"PluginDebuggingEnabled"
        } else {
            c"Show Core GUI in Explorer while Playing"
        };
        s.global(c"settings");
        unsafe { (api().call)(s.0, 0, 1) };
        let enabled = s.field(s.field(s.top(), c"Studio"), setting);
        if unsafe { (api().toboolean)(s.0, enabled) } == 0 {
            return warn(format!("Traceback unavailable: {key} is disabled."));
        }
    }
    if s.kind(root) == T_NIL {
        return missing();
    }
    s.truncate(root);
    // Keep the stack bounded regardless of the script's nesting depth.
    unsafe { (api().createtable)(s.0, 0, 1) };
    let slot = s.top();
    let mut current = root;
    for name in file.as_deref().into_iter().chain(parts) {
        let child = s.method(current, c"FindFirstChild", 1, |s| {
            s.str(name);
            unsafe { (api().pushboolean)(s.0, 1) };
            2
        });
        if s.kind(child) == T_NIL {
            return missing();
        }
        s.set(slot, c"script");
        s.truncate(slot);
        current = s.field(slot, c"script");
    }
    if avatar::is_a(s, current, "LuaSourceContainer") {
        send(
            0,
            Message::CollectionScript {
                id: id_of(s, current),
                line,
            },
        );
    }
}

pub(super) fn apply(s: S, action: &Inspect) {
    let (target, event, path) = match action {
        Inspect::Discover | Inspect::Disconnect => {
            for (service, key) in CHANNELS {
                let top = s.top();
                listen(s, service, key, matches!(action, Inspect::Discover));
                s.truncate(top);
            }
            return;
        }
        Inspect::Trace { path, line } => return trace(s, path, *line),
        Inspect::Attach(t) => (t, "AttachTarget", None),
        Inspect::Close(t) => (t, "CloseTarget", None),
        Inspect::Children(t, path) => (t, "RoactInspector.GetChildren", Some(path.as_str())),
        Inspect::Branch(t, path) => (t, "RoactInspector.GetBranch", Some(path.as_str())),
        Inspect::Fields(t, path, ..) => (t, "RoactInspector.GetFields", Some(path.as_str())),
        Inspect::Picking(t, _) => (t, "RoactInspector.SetPicking", None),
        Inspect::Highlight(t, Some(path)) => {
            (t, "RoactInspector.GetHighlight", Some(path.as_str()))
        }
        Inspect::Highlight(t, None) => (t, "RoactInspector.Dehighlight", None),
        Inspect::OpenPath(t, path) => (t, "RoactInspector.OpenPath", Some(path.as_str())),
        Inspect::Profile(t, action) => (
            t,
            match action {
                RoactProfile::Record(_) => "RoactInspector.SetProfiling",
                RoactProfile::Get { .. } => "RoactInspector.GetProfileData",
                RoactProfile::Clear => "RoactInspector.ClearProfileData",
                RoactProfile::Filter(_) => "RoactInspector.SetProfileFilter",
                RoactProfile::Search(_) => "RoactInspector.SetProfileSearchTerm",
                RoactProfile::Select(_) => "RoactInspector.SelectProfileInstance",
                RoactProfile::Sort { .. } => "RoactInspector.SortProfileData",
            },
            None,
        ),
    };
    if let Some((_, key)) = CHANNELS.get(target.channel as usize) {
        let link = s.field(REGISTRY, key);
        if s.kind(link) == T_TABLE {
            fire(s, link, event, Some(target), path, Some(action));
            if matches!(action, Inspect::Attach(_)) {
                fire(
                    s,
                    link,
                    "RoactInspector.GetChildren",
                    Some(target),
                    Some("[]"),
                    None,
                );
            }
        }
    }
}
