//! RoduxDevtools/Bin/main and Src/MainPlugin. The event belongs to the play
//! client VM. The shell receives snapshots and sends only indexed calls.
use super::*;
use renium_ipc::emulation::Rodux;
use serde_json::Value;

const FLAG: &str = "DebugEnableRoduxDevtools";
const EVENT: &str = "__RoduxDevtoolsPluginBridge";
const KEY: &CStr = c"renium.rodux";
const SLOT: &CStr = c"renium.rodux.connection";
pub(super) static OPEN: AtomicBool = AtomicBool::new(false);

pub(super) fn enabled(l: L) -> bool {
    internal_tool_allowed(l, FLAG, true)
}

pub(in crate::luau) fn client(l: L) {
    if OPEN.load(Acquire) && enabled(l) {
        let _ = run(l, |t| bind(S(t)));
    }
}

fn bind(s: S) {
    let workspace = s.global(c"workspace");
    let camera = s.field(workspace, c"CurrentCamera");
    let parent = if s.kind(camera) == T_NIL {
        workspace
    } else {
        camera
    };
    let mut event = find(s, parent, EVENT);
    if s.kind(event) == T_NIL
        || s.text(s.field(event, c"ClassName")).as_deref() != Some("BindableEvent")
    {
        event = new_instance(s, "BindableEvent");
        s.str(EVENT);
        s.set(event, c"Name");
        unsafe { (api().pushboolean)(s.0, 0) };
        s.set(event, c"Archivable");
        s.dup(parent);
        s.set(event, c"Parent");
    }
    s.dup(event);
    s.set(REGISTRY, KEY);
    connect(s, event, c"Event", batch);
    s.set(REGISTRY, SLOT);
}

fn scalar(s: S, i: c_int) -> Value {
    match s.kind(i) {
        T_NUMBER => {
            let n = s.number(i);
            if !n.is_finite() {
                serde_json::json!({"text": if n.is_nan() { "nan".to_owned() } else { n.to_string() }})
            } else if n.fract() == 0.
                && n.abs() < (1u64 << 53) as f64
                && n.to_bits() != (-0.0f64).to_bits()
            {
                (n as i64).into()
            } else {
                n.into()
            }
        }
        T_BOOLEAN => (unsafe { (api().toboolean)(s.0, i) } != 0).into(),
        T_STRING => s.text(i).unwrap().into(),
        T_NIL => Value::Null,
        _ => {
            // Preserve the engine's display text without turning it into a
            // quoted Luau string. Never invoke a proxy's __tostring.
            let display = |name: &CStr| {
                s.global(name);
                s.dup(i);
                unsafe { (api().call)(s.0, 1, 1) };
                let text = s.text(-1).unwrap_or_default();
                s.pop(1);
                text
            };
            let text = if s.kind(i) == T_USERDATA && display(c"typeof") == "userdata" {
                "userdata".into()
            } else {
                display(c"tostring")
            };
            serde_json::json!({"text": text})
        }
    }
}

// JSONEncode discards dictionary keys beside array entries and fails on
// cycles. Keep Reduce payloads as flat tables of key/value pairs. A [slot]
// references another table. The Lua worklist roots each table only once.
fn graph(s: S, root: c_int) -> Value {
    let a = api();
    unsafe { (a.createtable)(s.0, 0, 0) };
    let queue = s.top();
    let mut ids = std::collections::HashMap::new();
    let mut tables = Vec::new();
    let push = |i, ids: &mut std::collections::HashMap<_, usize>| {
        if s.kind(i) != T_TABLE {
            return scalar(s, i);
        }
        let next = ids.len();
        let id = ids
            .entry(unsafe { (a.topointer)(s.0, i) })
            .or_insert_with(|| {
                s.int(next as i64 + 1);
                s.dup(i);
                unsafe { (a.rawset)(s.0, queue) };
                next
            });
        Value::Array(vec![Value::from(*id)])
    };
    push(root, &mut ids);
    let (mut depth, mut end) = (0, 1);
    while tables.len() < ids.len() {
        if tables.len() == end {
            end = ids.len();
            depth += 1;
            if depth >= 100 {
                break;
            }
        }
        unsafe {
            (a.rawgeti)(s.0, queue, tables.len() as c_int + 1);
            (a.pushnil)(s.0);
        }
        let mut pairs = Vec::new();
        while unsafe { (a.next)(s.0, queue + 1) } != 0 {
            let v = s.top();
            pairs.push(push(v - 1, &mut ids));
            pairs.push(push(v, &mut ids));
            s.pop(1);
        }
        s.pop(1);
        tables.push(Value::Array(pairs));
    }
    s.pop(1);
    Value::Array(tables)
}

// The deepest envelope is props.event.props.listeners[i].connectTraceback.
// The only unbounded data is inside the three graph fields above.
fn envelope(s: S, index: c_int, depth: u8) -> Value {
    let mut out = serde_json::Map::new();
    unsafe { (api().pushnil)(s.0) };
    while unsafe { (api().next)(s.0, index) } != 0 {
        let v = s.top();
        let key = s.text(v - 1).unwrap_or_else(|| s.number(v - 1).to_string());
        let value = if s.kind(v) != T_TABLE {
            scalar(s, v)
        } else if depth == 3 && matches!(key.as_str(), "action" | "state" | "lastState") {
            graph(s, v)
        } else if depth == 3 && key == "listeners" {
            let len = unsafe { (api().objlen)(s.0, v) };
            Value::Array(
                (1..=len)
                    .map(|i| {
                        unsafe { (api().rawgeti)(s.0, v, i) };
                        let row = if s.kind(-1) == T_TABLE {
                            envelope(s, s.top(), 5)
                        } else {
                            Value::Null
                        };
                        s.pop(1);
                        row
                    })
                    .collect(),
            )
        } else if matches!(
            (depth, key.as_str()),
            (0, "props") | (1, "event") | (2, "props" | "altered")
        ) || depth == 1 && key.parse::<u32>().is_ok()
        {
            envelope(s, v, depth + 1)
        } else {
            Value::Null
        };
        out.insert(key, value);
        s.pop(1);
    }
    Value::Object(out)
}

unsafe extern "C-unwind" fn encode(l: L) -> c_int {
    let s = S(l);
    s.str(&envelope(s, 1, 0).to_string());
    1
}

unsafe extern "C-unwind" fn batch(l: L) -> c_int {
    let s = S(l);
    if !OPEN.load(Acquire) || s.kind(2) != T_TABLE || bytes(s, 1) != b"PluginBatchPackets" {
        return 0;
    }
    // MainPlugin protects each handler separately. Keep the same failure
    // boundary while still sending only one IPC update for the whole batch.
    let pcall = s.global(c"pcall");
    unsafe { (api().pushcclosurek)(l, encode, c"renium".as_ptr(), 0, std::ptr::null()) };
    let encoder = s.top();
    let mut json = String::new();
    // Keep the iteration key below the packet. All borrowed strings stay
    // rooted until truncate, including across the protected call.
    unsafe { (api().pushnil)(l) };
    while unsafe { (api().next)(l, 2) } != 0 {
        let packet = s.top();
        if s.kind(packet) == T_TABLE {
            let kind = s.str("type");
            unsafe { (api().rawget)(l, packet) };
            let name = bytes(s, kind);
            if matches!(name, b"updateEvent" | b"updateEvents") {
                s.dup(pcall);
                s.dup(encoder);
                s.dup(packet);
                unsafe { (api().call)(l, 2, 2) };
                if unsafe { (api().toboolean)(l, -2) } != 0 {
                    json.push(if json.is_empty() { '[' } else { ',' });
                    json.push_str(&String::from_utf8_lossy(bytes(s, -1)));
                } else {
                    let error = String::from_utf8_lossy(bytes(s, -1));
                    let name = String::from_utf8_lossy(name);
                    s.global(c"warn");
                    s.str(&format!("RoduxDevtools plugin encountered an error while processing packet '{name}': {error}"));
                    unsafe { (api().call)(l, 1, 0) };
                }
            } else {
                s.global(c"tostring");
                s.dup(kind);
                unsafe { (api().call)(l, 1, 1) };
                let name = String::from_utf8_lossy(bytes(s, -1));
                s.global(c"warn");
                s.str(&format!(
                    "RoduxDevtools plugin received an unknown packet type '{name}'"
                ));
                s.dup(packet);
                unsafe { (api().call)(l, 2, 0) };
            }
        }
        s.truncate(packet - 1);
    }
    if !json.is_empty() {
        json.push(']');
        emit(0, Update::RoduxPackets(json));
    }
    0
}

pub(super) fn send_call(s: S, action: Rodux) {
    let event = s.field(REGISTRY, KEY);
    let (name, index) = match action {
        Rodux::Observe(open) => {
            OPEN.store(open, Release);
            if !open {
                disconnect(s, &[SLOT]);
                unsafe { (api().pushnil)(s.0) };
                s.set(REGISTRY, KEY);
            } else if s.kind(event) == T_NIL {
                let run = s.service(c"RunService");
                let test =
                    |key| unsafe { (api().toboolean)(s.0, s.method(run, key, 1, |_| 0)) != 0 };
                if !test(c"IsEdit") && test(c"IsClient") {
                    bind(s);
                }
            }
            return;
        }
        _ if s.kind(event) == T_NIL => return,
        Rodux::Clear => ("Clear", None),
        Rodux::Fill(i) => ("_fillPluginStubAtIndex", Some(i)),
        Rodux::Revert(i) => ("RevertToStateAtIndex", Some(i)),
        Rodux::Undo(i) => ("UndoActionAtIndex", Some(i)),
        Rodux::Redo(i) => ("RedoActionAtIndex", Some(i)),
    };
    s.method(event, c"Fire", 0, |s| {
        s.str("DevtoolsCall");
        s.str(name);
        if let Some(i) = index {
            s.int(i.into());
            3
        } else {
            2
        }
    });
}
