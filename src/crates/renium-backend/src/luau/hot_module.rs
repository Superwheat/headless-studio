//! HotModuleReplacement/Bin. Apply and Reload belong to the play client.
//! Only the standalone DataModel can restart Play Solo.
use super::*;

const FLAG: &str = "EnableHotModuleReplacement";
static EDIT_ENABLED: OnceLock<bool> = OnceLock::new();
const WATCHES: &CStr = c"renium.hmr";
static RESTART: AtomicU64 = AtomicU64::new(0);
static GENERATION: AtomicU64 = AtomicU64::new(0);

// Invalidate queued requests as well as an already scheduled task.delay.
pub(super) fn cancel() {
    GENERATION.fetch_add(1, Relaxed);
    RESTART.store(0, Relaxed);
}

// Keep the standalone VM stepping only between StopPlaySolo and PlayStarted
// (at most ten seconds). Otherwise the frame gate can park before task.delay.
pub(super) fn restarting() -> bool {
    let deadline = RESTART.load(Relaxed);
    if deadline == 0 {
        return false;
    }
    if crate::frame::clock() < deadline {
        return true;
    }
    let _ = RESTART.compare_exchange(deadline, 0, Relaxed, Relaxed);
    false
}

// BindableFunction:Invoke can yield. Keep the two yielding calls on the
// engine's Luau stack, outside Rust callbacks and their borrowed arguments.
const APPLY: &str = r#"
local begin, finish, limit = ...
local roots = {Workspace=true, Players=true, ReplicatedFirst=true, ReplicatedStorage=true,
    StarterGui=true, StarterPack=true, StarterPlayer=true}
local function projectScript(script)
    if typeof(script) ~= "Instance" then return false end
    local root = script
    while root.Parent and root.Parent ~= game do root = root.Parent end
    return root.Parent == game and roots[root.ClassName]
end
return function(script, transforms, changed)
    if not projectScript(script) or typeof(changed) ~= "Instance" or not changed:IsA("BindableFunction") then return end
    local source, name, watches = begin(script)
    if not source then return end
    for _, transform in transforms do
        if typeof(transform) ~= "Instance" or not transform:IsA("BindableFunction") then return end
        source = transform:Invoke(source, name)
        if #source > limit then
            warn("HMR: Transformation result for " .. name .. " is too large, skipping")
            source = nil
            break
        end
    end
    if projectScript(script) then finish(script, source, function() changed:Invoke(script) end, watches) end
end
"#;

// A headless document already has the rollout in Edit. Solo uses that
// decision without declaring an Edit-only setting on the player.
pub(super) fn edit(l: L) {
    EDIT_ENABLED.get_or_init(|| emulation::flag(l, c"GetFastFlag", FLAG));
}

pub(super) fn client(l: L) {
    if !EDIT_ENABLED
        .get()
        .copied()
        .unwrap_or_else(|| emulation::plugin_flag(l, FLAG))
    {
        return;
    }
    // PlayStarted cancels the standalone retry loop.
    cancel();
    if let Err(e) = run(l, |t| {
        let s = S(t);
        let limit = s.method(s.global(c"game"), c"GetFastInt", 1, |s| {
            s.str("ScriptStringLimit");
            1
        });
        unsafe { (api().createtable)(t, 0, 0) };
        s.set(REGISTRY, WATCHES);
        compiled(s, APPLY);
        for f in [begin as CFn, finish] {
            unsafe { (api().pushcclosurek)(t, f, c"renium".as_ptr(), 0, std::ptr::null()) };
        }
        s.dup(limit);
        unsafe { (api().call)(t, 3, 1) };
        bind(s, "ApplyTransformations", s.top());
        unsafe { (api().pushcclosurek)(t, reload, c"renium".as_ptr(), 0, std::ptr::null()) };
        bind(s, "Reload", s.top());
    }) {
        line(format_args!("luau: HMR {e}"));
    }
}

fn bind(s: S, name: &str, callback: c_int) {
    let func = s.call_global(c"Instance", c"new", 1, |s| {
        s.str("BindableFunction");
        1
    });
    s.str(name);
    s.set(func, c"Name");
    s.dup(callback);
    s.set(func, c"OnInvoke");
    s.global(c"workspace");
    s.set(func, c"Parent");
}

fn unwatch(s: S, watches: c_int) {
    s.dup(1);
    unsafe { (api().rawget)(s.0, watches) };
    if s.kind(-1) != T_NIL {
        s.method(s.top(), c"Disconnect", 0, |_| 0);
        s.dup(1);
        unsafe {
            (api().pushnil)(s.0);
            (api().rawset)(s.0, watches);
        }
    }
}

unsafe extern "C-unwind" fn begin(l: L) -> c_int {
    let s = S(l);
    if !matches!(
        s.text(s.field(1, c"ClassName")).as_deref(),
        Some("LocalScript" | "Script" | "ModuleScript")
    ) {
        return 0;
    }
    let watches = s.field(REGISTRY, WATCHES);
    unwatch(s, watches);
    s.field(1, c"Source");
    s.method(1, c"GetFullName", 1, |_| 0);
    s.dup(watches);
    3
}

unsafe extern "C-unwind" fn finish(l: L) -> c_int {
    let s = S(l);
    // Invoke may have yielded across a soft reload or a newer apply.
    let watches = s.field(REGISTRY, WATCHES);
    if unsafe { (api().topointer)(l, watches) != (api().topointer)(l, 4) } {
        return 0;
    }
    unwatch(s, watches);
    if s.kind(2) == T_STRING {
        s.dup(2);
        s.set(1, c"Source");
    }
    let signal = s.method(1, c"GetPropertyChangedSignal", 1, |s| {
        s.str("Source");
        1
    });
    s.dup(1);
    s.method(signal, c"Connect", 1, |s| {
        s.dup(3);
        1
    });
    unsafe { (api().rawset)(l, watches) };
    0
}

unsafe extern "C-unwind" fn reload(l: L) -> c_int {
    let s = S(l);
    if unsafe { (api().toboolean)(l, 1) } == 0 {
        submit(0, Job::HardReload(GENERATION.load(Relaxed)));
        return 0;
    }
    let rs = s.service(c"RunService");
    s.method(rs, c"Stop", 0, |_| 0);
    let watches = s.field(REGISTRY, WATCHES);
    unsafe { (api().pushnil)(l) };
    while unsafe { (api().next)(l, watches) } != 0 {
        s.method(s.top(), c"Disconnect", 0, |_| 0);
        s.pop(1);
    }
    unsafe { (api().createtable)(l, 0, 0) };
    s.set(REGISTRY, WATCHES);
    s.method(rs, c"Run", 0, |_| 0);
    0
}

pub(super) fn hard_reload(l: L, generation: u64) {
    if generation != GENERATION.load(Relaxed) {
        return;
    }
    if let Err(e) = run(l, |t| {
        let s = S(t);
        s.global(c"warn");
        s.str("HMR: Hard Reloading");
        unsafe { (api().call)(t, 1, 0) };
        s.method(s.service(c"PlacesService"), c"StopPlaySolo", 0, |_| 0);
        if generation == GENERATION.load(Relaxed) {
            // Each invocation starts its own retry task. PlayStarted cancels
            // the entire generation, but a second invocation must not cancel
            // an earlier StopPlaySolo or extend its ten-second lifetime.
            let deadline = crate::frame::clock() + 10_000;
            RESTART.store(deadline, Relaxed);
            retry(s, generation, deadline);
        }
    }) {
        RESTART.store(0, Relaxed);
        line(format_args!("luau: HMR hard reload {e}"));
    }
}

fn retry(s: S, generation: u64, deadline: u64) {
    s.call_global(c"task", c"delay", 0, |s| {
        s.num(0.1);
        unsafe {
            (api().pushcclosurek)(s.0, start, c"renium".as_ptr(), 0, std::ptr::null());
        }
        s.num(generation as f64);
        s.num(deadline as f64);
        4
    });
}

unsafe extern "C-unwind" fn start(l: L) -> c_int {
    let s = S(l);
    let generation = s.number(1) as u64;
    let deadline = s.number(2) as u64;
    if generation != GENERATION.load(Relaxed) || crate::frame::clock() >= deadline {
        return 0;
    }
    let places = s.service(c"PlacesService");
    s.global(c"pcall");
    s.field(places, c"StartPlaySolo");
    s.dup(places);
    unsafe { (api().call)(l, 2, 2) };
    if unsafe { (api().toboolean)(l, -2) } == 0 {
        let _ = RESTART.compare_exchange(deadline, 0, Relaxed, Relaxed);
        line(format_args!("luau: HMR restart {:?}", s.text(-1)));
    } else if generation == GENERATION.load(Relaxed) && crate::frame::clock() < deadline {
        retry(s, generation, deadline);
    }
    0
}
