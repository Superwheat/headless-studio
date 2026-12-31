//! Collection handles are live only in their owning simulation VM. Sample
//! them on its heartbeat, including in Run where loadstring is unavailable.
use super::*;
use renium_ipc::{CollectionAction, Message};
use serde_json::{Value as Json, json};

fn table(s: S) -> c_int {
    unsafe { (api().createtable)(s.0, 0, 0) };
    s.top()
}
fn at(s: S, list: c_int, i: c_int) -> c_int {
    unsafe { (api().rawgeti)(s.0, list, i) };
    s.top()
}
fn len(s: S, list: c_int) -> c_int {
    unsafe { (api().objlen)(s.0, list) }
}
fn truth(s: S, idx: c_int) -> bool {
    unsafe { (api().toboolean)(s.0, idx) != 0 }
}
fn set_enabled(s: S, obj: c_int, on: bool) {
    unsafe { (api().pushboolean)(s.0, on as c_int) };
    s.set(obj, c"Enabled");
}

// Attach an instance set to the array so membership and union are constant time.
fn add(s: S, list: c_int, obj: c_int) {
    s.dup(obj);
    unsafe { (api().rawget)(s.0, list) };
    let seen = truth(s, -1);
    s.pop(1);
    if !seen {
        s.int(i64::from(len(s, list)) + 1);
        s.dup(obj);
        unsafe { (api().rawset)(s.0, list) };
        s.dup(obj);
        s.int(1);
        unsafe { (api().rawset)(s.0, list) };
    }
}
unsafe extern "C-unwind" fn member(l: L) -> c_int {
    let s = S(l);
    let list = s.field(REGISTRY, c"renium.members");
    add(s, list, 1);
    0
}

fn contains(s: S, list: c_int, obj: c_int) -> bool {
    s.dup(obj);
    unsafe { (api().rawget)(s.0, list) };
    let found = truth(s, -1);
    s.pop(1);
    found
}

// The guest uses generalized Luau iteration. A Debug table can expose its
// records through __iter instead of storing fields directly. Keep each
// record itself live so changing Enabled writes to the original object.
unsafe extern "C-unwind" fn fields(l: L) -> c_int {
    let s = S(l);
    s.global(c"getmetatable");
    s.dup(1);
    unsafe { (api().call)(l, 1, 1) };
    let mt = s.top();
    if s.kind(mt) != T_TABLE || s.kind(s.field(mt, c"__iter")) != T_FUNCTION {
        s.dup(1);
        return 1;
    }
    s.dup(1);
    unsafe { (api().call)(l, 1, 3) };
    let f = s.top() - 2;
    let result = table(s);
    let mut last = None::<String>;
    loop {
        s.dup(f);
        s.dup(f + 1);
        match &last {
            Some(key) => s.str(key),
            None => s.dup(f + 2),
        };
        unsafe { (api().call)(l, 2, 2) };
        last = s.text(-2);
        if last.is_none() {
            break;
        }
        unsafe { (api().rawset)(l, result) };
    }
    s.truncate(result);
    1
}

fn callbacks(s: S, debug: c_int, group: &str, change: Option<(&str, bool)>, out: &mut Vec<Json>) {
    if s.kind(debug) != T_TABLE {
        return;
    }
    unsafe { (api().pushcclosurek)(s.0, fields, c"fields".as_ptr(), 0, std::ptr::null()) };
    s.dup(debug);
    unsafe { (api().call)(s.0, 1, 1) };
    let debug = s.top();
    unsafe { (api().pushnil)(s.0) };
    while unsafe { (api().next)(s.0, debug) } != 0 {
        let rec = s.top();
        let key = s.text(rec - 1).unwrap_or_default();
        match key.as_str() {
            "OnPropertyChanged" | "OnAttributeChanged" if group.is_empty() => {
                callbacks(s, rec, &key, change, out)
            }
            "Id" | "Size" | "Root" | "Query" | "Enabled" | "Contains" if group.is_empty() => {}
            _ => {
                let name = if group.is_empty() {
                    key
                } else {
                    format!("{group}.{key}")
                };
                if let Some((_, on)) = change.filter(|(k, _)| *k == name) {
                    set_enabled(s, rec, on)
                }
                let enabled = truth(s, s.field(rec, c"Enabled"));
                s.pop(1);
                let script = s.text(s.field(rec, c"ScriptName")).unwrap_or_default();
                s.pop(1);
                let line = s.number(s.field(rec, c"LineNumber")).max(1.) as u32;
                s.pop(1);
                let runtime = s.number(s.field(rec, c"Runtime"));
                out.push(json!({"name":name,"enabled":enabled,"script":script,"line":line,"runtime":runtime}));
            }
        }
        s.truncate(rec - 1);
    }
    s.pop(1);
}

/// The registry table `key`, created on first use.
fn registry(s: S, key: &CStr) -> c_int {
    let t = s.field(REGISTRY, key);
    if s.kind(t) == T_TABLE {
        return t;
    }
    s.pop(1);
    fresh(s, key)
}
fn fresh(s: S, key: &CStr) -> c_int {
    let t = table(s);
    s.dup(t);
    s.set(REGISTRY, key);
    t
}

/// guestLogic.selectionMatches: the selection is exactly the set.
fn matches(s: S, list: c_int, set: c_int) -> bool {
    len(s, list) == len(s, set)
        && (1..=len(s, list)).all(|i| {
            let hit = contains(s, set, at(s, list, i));
            s.pop(1);
            hit
        })
}

/// GuestController.findBySegments from `game`: a name may itself contain
/// dots, so try each prefix of the remaining segments, child by child.
fn resolve(s: S, node: c_int, segs: &[&str], targets: c_int) -> bool {
    if segs.is_empty() {
        add(s, targets, node);
        return true;
    }
    let children = s.method(node, c"GetChildren", 1, |_| 0);
    let found = (1..=segs.len()).any(|k| {
        let name = segs[..k].join(".");
        (1..=len(s, children)).any(|i| {
            let child = at(s, children, i);
            let named = s.text(s.field(child, c"Name")).as_deref() == Some(name.as_str());
            s.pop(1);
            let hit = named && resolve(s, child, &segs[k..], targets);
            s.truncate(children);
            hit
        })
    });
    s.truncate(children - 1);
    found
}

fn has_highlights(s: S, highlights: c_int) -> bool {
    unsafe { (api().pushnil)(s.0) };
    let any = unsafe { (api().next)(s.0, highlights) } != 0;
    if any {
        s.pop(2);
    }
    any
}

fn snapshot(s: S, handles: c_int, filter: &str, action: &CollectionAction) -> Json {
    let selection = s.service(c"Selection");
    let selected = s.method(selection, c"Get", 1, |_| 0);
    let mut highlights = registry(s, c"renium.highlights");
    let mut applied = registry(s, c"renium.applied");
    // Guest's SelectionChanged handler: a selection the user changed clears
    // every highlight unless it is the one the debugger applied.
    let seen = s.field(REGISTRY, c"renium.seen");
    if *action == CollectionAction::ClearHighlights {
        highlights = fresh(s, c"renium.highlights");
    } else if s.kind(seen) == T_TABLE
        && !matches(s, selected, seen)
        && !matches(s, selected, applied)
        && has_highlights(s, highlights)
    {
        highlights = fresh(s, c"renium.highlights");
        applied = fresh(s, c"renium.applied");
        send(0, Message::Collections(renium_ipc::GUEST_SELECTION_CLEARED));
    }
    // CollectionsProvider.toggleHighlight; an id leaves the set entirely.
    if let CollectionAction::Highlight(id) = action {
        s.num(*id as f64);
        s.dup(-1);
        unsafe { (api().rawget)(s.0, highlights) };
        let on = !truth(s, -1);
        s.pop(1);
        unsafe {
            if on {
                (api().pushboolean)(s.0, 1)
            } else {
                (api().pushnil)(s.0)
            }
            (api().rawset)(s.0, highlights)
        };
    }
    // GuestController.buildContainsTargetSet.
    let targets = (!filter.is_empty()).then(|| {
        let targets = table(s);
        if filter == "selection" {
            for i in 1..=len(s, selected) {
                add(s, targets, at(s, selected, i));
                s.pop(1);
            }
        } else {
            let game = s.global(c"game");
            resolve(s, game, &filter.split('.').collect::<Vec<_>>(), targets);
            s.pop(1);
        }
        targets
    });
    let members = table(s);
    let previous = s.field(REGISTRY, c"renium.collections");
    let old_ids = s.field(REGISTRY, c"renium.collectionIds");
    let count = len(s, handles);
    // 7511587 retired the flag and left only callbacks in Debug. Detect that
    // layout once per guest and keep its ID counter across empty samples.
    let tracked = s.kind(previous) == T_TABLE;
    let top_level = tracked
        || count > 0 && {
            let debug = s.field(at(s, handles, 1), c"Debug");
            let callbacks_only = truth(s, debug) && s.kind(s.field(debug, c"Id")) == T_NIL;
            s.truncate(old_ids);
            callbacks_only || emulation::flag(s.0, c"GetFastFlag", "CollectionTopLevelAccessors")
        };
    let ids = top_level.then(|| table(s));
    let mut entries = Vec::with_capacity(count as usize);
    let mut cursor = 1;
    let (mut remaining, mut last_id) = if tracked {
        let last = s.number(at(s, old_ids, 0)) as u64;
        s.pop(1);
        (len(s, previous), last)
    } else {
        (0, 0)
    };
    for i in 1..=count {
        let handle = at(s, handles, i);
        // GuestController.refreshLiveEntries uses engine equality on fresh
        // userdata. Resume after the last match and wrap if handles moved.
        let prior = if remaining > 0 {
            let find = |start: c_int| {
                let idx = s.call_global(c"table", c"find", 1, |s| {
                    s.dup(previous);
                    s.dup(handle);
                    s.int(start.into());
                    3
                });
                let n = s.number(idx) as c_int;
                s.truncate(handle);
                n
            };
            match find(cursor) {
                0 if cursor > 1 => find(1),
                n => n,
            }
        } else {
            0
        };
        let debug = s.field(handle, c"Debug");
        let fields = if top_level { handle } else { debug };
        if !top_level && !truth(s, debug) {
            s.truncate(handle - 1);
            continue;
        }
        let id = if !top_level {
            s.number(s.field(fields, c"Id")) as u64
        } else if prior > 0 {
            cursor = prior + 1;
            remaining -= 1;
            s.number(at(s, old_ids, prior)) as u64
        } else {
            last_id += 1;
            last_id
        };
        s.truncate(debug);
        if let Some(ids) = ids {
            s.int(i.into());
            s.int(id as i64);
            unsafe { (api().rawset)(s.0, ids) };
        }
        s.num(id as f64);
        unsafe { (api().rawget)(s.0, highlights) };
        let highlight = truth(s, -1);
        s.pop(1);
        let change = match action {
            CollectionAction::Toggle {
                id: k,
                callback,
                enabled,
            } if *k == id => Some((callback.as_str(), *enabled)),
            _ => None,
        };
        if let Some(("", on)) = change {
            set_enabled(s, handle, on)
        }
        let mut found = false;
        if highlight || targets.is_some() {
            let objects = table(s);
            s.dup(objects);
            s.set(REGISTRY, c"renium.members");
            s.method(handle, c"ForEach", 0, |s| {
                unsafe {
                    (api().pushcclosurek)(s.0, member, c"member".as_ptr(), 0, std::ptr::null())
                };
                1
            });
            for j in 1..=len(s, objects) {
                let obj = at(s, objects, j);
                if highlight {
                    add(s, members, obj)
                }
                found = found || targets.is_some_and(|t| contains(s, t, obj));
                s.truncate(objects);
            }
            unsafe { (api().pushnil)(s.0) };
            s.set(REGISTRY, c"renium.members");
            s.truncate(debug);
        }
        let mut records = Vec::new();
        callbacks(s, debug, "", change, &mut records);
        s.truncate(fields);
        let enabled = s.field(fields, c"Enabled");
        let size = if top_level {
            s.method(handle, c"GetCount", 1, |_| 0)
        } else {
            s.field(fields, c"Size")
        };
        entries.push(json!({
            "id":id, "query":s.text(s.field(fields,c"Query")).unwrap_or_default(),
            "enabled":s.kind(enabled) == T_NIL || truth(s,enabled),
            "count":s.number(size) as usize,
            "highlight":highlight,"contains":found,"callbacks":records,
        }));
        s.truncate(handle - 1);
    }
    if let Some(ids) = ids {
        s.int(0);
        s.int(last_id as i64);
        unsafe { (api().rawset)(s.0, ids) };
        s.dup(handles);
        s.set(REGISTRY, c"renium.collections");
        s.dup(ids);
        s.set(REGISTRY, c"renium.collectionIds");
    }
    // GuestController.applyHighlightSelection, on setHighlights and on each
    // heartbeat sample while anything is highlighted.
    if matches!(
        action,
        CollectionAction::Highlight(_) | CollectionAction::ClearHighlights
    ) || *action == CollectionAction::Sample && has_highlights(s, highlights)
    {
        let empty = len(s, members) == 0;
        if !empty || matches(s, selected, applied) {
            s.method(selection, c"Set", 0, |s| {
                let list = table(s);
                for i in 1..=len(s, members) {
                    s.int(i.into());
                    at(s, members, i);
                    unsafe { (api().rawset)(s.0, list) };
                }
                1
            });
        }
        applied = if empty { table(s) } else { members };
        s.dup(applied);
        s.set(REGISTRY, c"renium.applied");
    }
    // GuestController.getSelectionCount, and the selection the next job
    // compares against to tell a user's change from its own.
    let now = s.method(selection, c"Get", 1, |_| 0);
    let count = if len(s, applied) > 0 && matches(s, now, applied) {
        0
    } else {
        len(s, now)
    };
    let seen = table(s);
    for i in 1..=len(s, now) {
        add(s, seen, at(s, now, i));
        s.pop(1);
    }
    s.set(REGISTRY, c"renium.seen");
    json!({"entries":entries,"selectionCount":count,"sample":*action == CollectionAction::Sample})
}

// Arm one selection invalidation for the VM that supplied the snapshot.
// The host owns the filter and requests a fresh, sequenced publication.
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

/// GuestController republishes on its own DataModel's SelectionChanged while
/// the debugger samples it.
pub(super) unsafe extern "C-unwind" fn on_selection(l: L) -> c_int {
    if ACTIVE.load(Relaxed) != 0
        && ACTIVE
            .compare_exchange(global_of(l), 0, Relaxed, Relaxed)
            .is_ok()
    {
        send(0, Message::Collections(""));
    }
    0
}

// guestLogic.resolveScript: keep the first suffix and leaf candidates
// while looking for an exact match, in the guest's GetDescendants order.
fn resolve_script(s: S, path: &str) -> Option<String> {
    let suffix = path.strip_prefix("...").unwrap_or(path);
    let name = path.rsplit('.').next()?;
    let list = s.method(s.global(c"game"), c"GetDescendants", 1, |_| 0);
    let (mut partial, mut leaf) = (None, None);
    for i in 1..=len(s, list) {
        let obj = at(s, list, i);
        if truth(
            s,
            s.method(obj, c"IsA", 1, |s| {
                s.str("LuaSourceContainer");
                1
            }),
        ) {
            let full = s.text(s.method(obj, c"GetFullName", 1, |_| 0))?;
            if full == path {
                return Some(full);
            }
            if partial.is_none() && !suffix.is_empty() && full.ends_with(suffix) {
                partial = Some(full);
            } else if partial.is_none()
                && leaf.is_none()
                && !name.is_empty()
                && s.text(s.field(obj, c"Name")).as_deref() == Some(name)
            {
                leaf = Some(full);
            }
        }
        s.pop(s.top() - list);
    }
    partial.or(leaf)
}

pub(super) fn sample(l: L, request: u64, filter: &str, action: &CollectionAction) {
    if let CollectionAction::Script { path, line } = action {
        if !path.is_empty()
            && let Err(e) = run(l, |t| {
                let s = S(t);
                if let Some(path) = resolve_script(s, path) {
                    send(
                        request,
                        Message::DebugCollections {
                            contains: "",
                            action: CollectionAction::OpenScript { path, line: *line },
                        },
                    );
                } else {
                    s.global(c"warn");
                    s.str(&format!(
                        "[CollectionDebugger] could not find script '{path}' to open"
                    ));
                    unsafe { (api().call)(t, 1, 0) };
                }
            })
        {
            fail(
                request,
                &format!("[CollectionDebugger] OpenScript failed: {e}"),
            );
        }
        return;
    }
    // Selection:Set from applyHighlightSelection can fire synchronously.
    ACTIVE.store(0, Relaxed);
    if *action == CollectionAction::Release {
        let s = S(l);
        for key in [
            c"renium.applied",
            c"renium.collectionIds",
            c"renium.collections",
            c"renium.highlights",
            c"renium.members",
            c"renium.seen",
        ] {
            unsafe { (api().pushnil)(l) };
            s.set(REGISTRY, key);
        }
        return;
    }
    let mut found = false;
    for service_name in [c"CollectionService", c"AuroraScriptService"] {
        let result = run(l, |t| {
            let s = S(t);
            let service = s.service(service_name);
            let handles = s.method(service, c"GetAllCollections", 1, |_| 0);
            found = true;
            let data = snapshot(s, handles, filter, action).to_string();
            if data.len() + 256 > renium_ipc::MAX_PAYLOAD {
                fail(request, "Collection snapshot exceeds MAX_PAYLOAD");
            } else {
                send(request, Message::Collections(&data));
                ACTIVE.store(global_of(l), Relaxed);
            }
        });
        if found {
            if let Err(e) = result {
                fail(request, &e)
            }
            return;
        }
    }
    let data =
        json!({"entries":[], "selectionCount":0, "sample":*action == CollectionAction::Sample});
    send(request, Message::Collections(&data.to_string()));
}
