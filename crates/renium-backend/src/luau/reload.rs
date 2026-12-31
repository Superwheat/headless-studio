//! Reload Script: what a running test has of a script starts anew with its changed text.
use super::*;
use std::sync::atomic::AtomicU32;

/// `ScriptContext`'s reload of a ModuleScript. It takes the `shared_ptr` over.
type Module = unsafe extern "C-unwind" fn(context: usize, module: *mut [usize; 2]);
static MODULE: OnceLock<Module> = OnceLock::new();

/// Studio turns the script off and on again (`reloadLiveScript`, 0x84f09f0), in its own DataModel.
/// Here every copy does, where it runs. The one of a player has a GUID of its own.
const ANEW: &str = r#"
local guid, source, reload = ...
local service = game:GetService("UGCValidationService")
local client = not game:GetService("RunService"):IsServer()
local scripts, first = {}, nil
for _, script in game:GetDescendants() do
    if script:IsA("LuaSourceContainer") then
        table.insert(scripts, script)
        if service:GetPropertyValue(script, "ScriptGuid") == guid then first = script end
    end
end
local name, class, old = first and first.Name, first and first.ClassName, first and first.Source
for _, script in scripts do
    if script.Name == name and script.ClassName == class and script.Source == old then
        script.Source = source
        if class == "ModuleScript" then
            reload(script)
        elseif script.Enabled and client == (class == "LocalScript" or script.RunContext == Enum.RunContext.Client) then
            script.Enabled = false
            script.Enabled = true
        end
    end
end
"#;

pub(super) fn install(module: usize) {
    // SAFETY: the method located by prep for this image.
    let _ = MODULE.set(unsafe { std::mem::transmute::<usize, Module>(module) });
}

/// `restart(guid, source)`: in each DataModel of the test that this process has.
pub(super) unsafe extern "C-unwind" fn everywhere(l: L) -> c_int {
    let s = S(l);
    let [guid, source] = [1, 2].map(|at| s.text(at).unwrap_or_default());
    let alone = crate::LAUNCH.get().is_some_and(|l| l.role.is_some());
    for kind in [Kind::PlayServer, Kind::PlayClient] {
        let kind = if alone { Kind::Edit } else { kind };
        submit(0, Job::Restart(kind, guid.clone(), source.clone()));
        if alone {
            break;
        }
    }
    0
}

pub(super) fn restart(l: L, guid: &str, source: &str) {
    if let Err(e) = run(l, |t| {
        let s = S(t);
        compiled(s, ANEW);
        s.str(guid);
        s.str(source);
        unsafe {
            (api().pushcclosurek)(t, module, c"renium".as_ptr(), 0, std::ptr::null());
            (api().call)(t, 3, 0);
        }
    }) {
        line(format_args!("luau: Reload Script {e}"));
    }
}

unsafe extern "C-unwind" fn module(l: L) -> c_int {
    let s = S(l);
    let Some(reload) = MODULE.get() else { return 0 };
    let context = s.service(c"ScriptContext");
    // SAFETY: an Instance userdata holds its shared_ptr, whose strong count is at 8 of the control
    // block: the reload gets a reference of its own.
    unsafe {
        let mut held = *((api().topointer)(l, 1) as *const [usize; 2]);
        (*((held[1] + 8) as *const AtomicU32)).fetch_add(1, Relaxed);
        reload(*((api().topointer)(l, context) as *const usize), &mut held);
    }
    0
}
