//! Native Luau driver on the engine's own built-in plugin VMs.
//!
//! The engine registers its globals from a `luaL_Reg` array each time it creates a VM. Before
//! the first VM exists the bridge points that array's `require` entry at a hook. The hook
//! runs on plugin threads, inside the DataModel's own step and lock, and calls the original
//! `require` after one bootstrap per VM. Bootstrap runs on a new thread of the calling plugin
//! thread, so it inherits that thread's identity: built-in plugins run as RobloxScript, which
//! reaches `StartPageService` and every PluginSecurity service. VMs without that capability
//! (user plugins) are left alone.
//!
//! Document operations are fixed sequences of C API calls made from a C function resumed on a
//! fresh thread, so a Luau error returns as a status instead of unwinding into the engine.
//! Services that yield or need Luau source (accounts, Toolbox, scripting) live in
//! `backend.luau`, compiled by the engine's own `loadstring` (see `compile`). Commands are
//! queued by the bridge thread and drained by a C closure on `RunService.Heartbeat` of the
//! session that serves them.
use crate::trace::line;
use core::ffi::{CStr, c_char, c_int, c_void};
use serde::Deserialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::CString;
use std::sync::atomic::{
    AtomicBool, AtomicI32, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering::*,
};
use std::sync::{Arc, Mutex, OnceLock};
use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;

mod accessory_export;
mod activity_feed;
mod adaptive_animation;
mod animation_clip;
mod animation_graph;
mod avatar;
mod avatar_importer;
mod avatar_preview;
mod avatar_save;
mod avatar_setup;
mod avatar_test;
pub(crate) mod bytecode;
mod cage_migration;
mod collections;
mod constraint_tool;
pub(crate) use constraint_tool::insert as constraint_action;
mod drafts;
mod drag_selection;
mod drag_snap;
pub(crate) mod due_threads;
mod dynamic_head;
mod emulation;
mod fitting;
mod fonts;
mod hang_monitor;
mod hot_module;
pub(crate) mod images;
mod import_assets;
mod inbox;
pub mod language;
pub(crate) mod last_threads;
pub mod log;
mod login_page;
mod material_picker;
pub mod members;
#[cfg(feature = "oracle")]
pub mod oracle;
pub(crate) mod own_work;
mod place_security;
mod plugin_texts;
mod publish_place;
mod reload;
pub(crate) mod stands;
mod style_editor;
mod team_changes;
mod team_create;
mod text_doc_editor;
mod texture_generator;
mod texture_viewer;
mod ui_editor;

type L = *mut c_void;
type CFn = unsafe extern "C-unwind" fn(L) -> c_int;

const REGISTRY: c_int = -10000;
const GLOBALS: c_int = -10002;
const T_NIL: c_int = 0;
const T_BOOLEAN: c_int = 1;
const T_NUMBER: c_int = 3;
const T_VECTOR: c_int = 4;
const T_STRING: c_int = 5;
const T_TABLE: c_int = 6;
const T_FUNCTION: c_int = 7;
const T_USERDATA: c_int = 8;
/// Children per page; well under the 1 MiB frame limit for any name length the engine allows.
const PAGE: usize = 512;

/// The manifest's `luau` section, written by `renium-prep`.
#[derive(Deserialize)]
pub struct Rules {
    global_offset: u32,
    require_slot: u32,
    require: u32,
    api: HashMap<String, u32>,
    context: u32,
    context_flags: u32,
    context_bit: u32,
    identity: [u32; 3],
    #[serde(default)]
    thread_script: Option<usize>,
    loadstring_gate: u32,
    client_gate: u32,
    client_allow: u32,
    parent_lock: u32,
    #[serde(default)]
    plugin_mouse: Option<[u32; 6]>,
    #[serde(default)]
    own_work: Option<own_work::Rule>,
    #[serde(default)]
    new_page: Option<[usize; 2]>,
    #[serde(default)]
    thread_classes: Option<usize>,
    #[serde(default)]
    draws: Vec<usize>,
    #[serde(default)]
    members: Option<members::Rule>,
    #[serde(default)]
    language: Option<language::Rule>,
    #[serde(default)]
    compile: Option<bytecode::Rule>,
    #[serde(default)]
    log: Option<log::Rule>,
    #[serde(default)]
    cancel: Option<(u32, u32)>,
    #[serde(default)]
    gui_id: Option<usize>,
    #[serde(default)]
    unsaved: Option<usize>,
    #[serde(default)]
    unsaved_by: Option<[usize; 5]>,
    insertion_hash: Option<[usize; 2]>,
    serialize_place: Option<[usize; 2]>,
    #[serde(default)]
    attributes: Option<[usize; 4]>,
    #[serde(default)]
    reparent: Option<[usize; 2]>,
    #[serde(default)]
    saver: Option<crate::worker::Saver>,
    #[serde(default)]
    server_test: Option<crate::worker::ServerTest>,
    #[serde(default)]
    place_text: Option<crate::place_text::Rule>,
    #[serde(default)]
    due_threads: Option<due_threads::Rule>,
    #[serde(default)]
    leaving: Option<[usize; 3]>,
    #[serde(default)]
    hang_monitor: Option<hang_monitor::Rule>,
    #[serde(default)]
    selection_colors: Option<usize>,
    #[serde(default)]
    fonts: Option<fonts::Rule>,
}

macro_rules! api {
    ($($name:ident: $sym:literal fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        struct Api { $($name: unsafe extern "C-unwind" fn($($arg),*) $(-> $ret)?,)* }
        impl Api {
            fn resolve(base: usize, rules: &Rules) -> Result<Self, String> {
                Ok(Self { $($name: {
                    let rva = *rules.api.get($sym).ok_or(concat!("manifest lacks ", $sym))?;
                    // SAFETY: an RVA of the mapped host image recorded for this release.
                    unsafe {
                        std::mem::transmute::<usize, unsafe extern "C-unwind" fn($($arg),*) $(-> $ret)?>(
                            base + rva as usize,
                        )
                    }
                },)* })
            }
        }
    };
}

api! {
    newthread: "lua_newthread" fn(L) -> L;
    pushcclosurek: "lua_pushcclosurek" fn(L, CFn, *const c_char, c_int, *const c_void);
    settop: "lua_settop" fn(L, c_int);
    gettop: "lua_gettop" fn(L) -> c_int;
    type_: "lua_type" fn(L, c_int) -> c_int;
    tolstring: "lua_tolstring" fn(L, c_int, *mut usize) -> *const c_char;
    tonumberx: "lua_tonumberx" fn(L, c_int, *mut c_int) -> f64;
    toboolean: "lua_toboolean" fn(L, c_int) -> c_int;
    pushlstring: "lua_pushlstring" fn(L, *const c_char, usize);
    pushnumber: "lua_pushnumber" fn(L, f64);
    pushinteger: "lua_pushinteger" fn(L, c_int);
    pushboolean: "lua_pushboolean" fn(L, c_int);
    pushnil: "lua_pushnil" fn(L);
    pushvalue: "lua_pushvalue" fn(L, c_int);
    getfield: "lua_getfield" fn(L, c_int, *const c_char) -> c_int;
    setfield: "lua_setfield" fn(L, c_int, *const c_char);
    createtable: "lua_createtable" fn(L, c_int, c_int);
    rawget: "lua_rawget" fn(L, c_int) -> c_int;
    rawset: "lua_rawset" fn(L, c_int);
    rawgeti: "lua_rawgeti" fn(L, c_int, c_int) -> c_int;
    objlen: "lua_objlen" fn(L, c_int) -> c_int;
    call: "lua_call" fn(L, c_int, c_int);
    resume: "lua_resume" fn(L, L, c_int) -> c_int;
    next: "lua_next" fn(L, c_int) -> c_int;
    topointer: "lua_topointer" fn(L, c_int) -> *const c_void;
}

static API: OnceLock<Api> = OnceLock::new();
type Gc = unsafe extern "C-unwind" fn(L, c_int, c_int) -> c_int;
static GC: OnceLock<Gc> = OnceLock::new();
type CanAddChild = unsafe extern "C-unwind" fn(usize, usize, bool) -> bool;
static CAN_ADD_CHILD: OnceLock<CanAddChild> = OnceLock::new();
static PLAIN_BYTECODE: OnceLock<&AtomicBool> = OnceLock::new();
/// `InsertObjectUtils`' sizes, colors and children of a new object: `(shared_ptr<Instance>,
/// DataModel*, service)`. It drops the pointer and ends with a call to the service's slot 5.
type NewObject =
    unsafe extern "C-unwind" fn(*const [usize; 2], usize, &&[unsafe extern "C" fn(); 8]);
static NEW_OBJECT: OnceLock<NewObject> = OnceLock::new();
static GLOBAL_OFFSET: AtomicUsize = AtomicUsize::new(0);
static REQUIRE: AtomicUsize = AtomicUsize::new(0);
/// `loadstring`'s thread context accessor (absolute), its flags byte and RobloxScript bit.
static CONTEXT: AtomicUsize = AtomicUsize::new(0);
static CONTEXT_FLAGS: AtomicUsize = AtomicUsize::new(0);
static CONTEXT_BIT: AtomicUsize = AtomicUsize::new(0);
/// A thread's identity lies at `[[lua_State+IDENTITY[0]]+IDENTITY[1]]`, `IDENTITY[2]` bytes long.
static IDENTITY: OnceLock<[u32; 3]> = OnceLock::new();
/// Where the same data has the script a thread belongs to, a `weak_ptr`.
static THREAD_SCRIPT: OnceLock<Option<usize>> = OnceLock::new();
/// The `LoadStringEnabled` byte of a `ServerScriptService` instance.
static LOADSTRING_GATE: AtomicUsize = AtomicUsize::new(0);
/// A network client's gate instead: a dword past the DataModel instance and its allowed value.
static CLIENT_GATE: AtomicUsize = AtomicUsize::new(0);
static CLIENT_ALLOW: AtomicUsize = AtomicUsize::new(0);
/// The byte of an instance whose bit 0 locks its Parent.
static PARENT_LOCK: AtomicUsize = AtomicUsize::new(0);
static GUI_ID: AtomicUsize = AtomicUsize::new(0);
static PLUGIN_MOUSE: OnceLock<[usize; 6]> = OnceLock::new();
static PLUGIN_MANAGER: AtomicUsize = AtomicUsize::new(0);
static EDIT_DM: AtomicUsize = AtomicUsize::new(0);
static MOUSE_OWNER: AtomicUsize = AtomicUsize::new(0);

/// The edited place's `DataModel`, for its own step.
pub(crate) fn edit_data_model() -> usize {
    EDIT_DM.load(Acquire)
}

fn api() -> &'static Api {
    API.get().expect("installed before any VM")
}

static NEW_PAGE: AtomicUsize = AtomicUsize::new(0);
static THREAD_CLASSES: AtomicBool = AtomicBool::new(false);

/// Loading a player's modules leaves strings and closures scattered among thousands of dead
/// coroutines. Separate the 136-byte threads and 720-byte stacks, and keep smaller allocations
/// off the 384-byte call frame pages. Each VM uses 36 of 40 slots for each kind of page.
pub(crate) fn thread_classes(base: usize, rules: &Rules) {
    if !crate::headless::no_shell()
        || crate::launch::test_server()
        || !crate::speed::Speed::LuauPages.on()
    {
        return;
    }
    let sizes = match rules.thread_classes {
        Some(at) => base + at,
        None if crate::fixed::known() => crate::fixed::at(0xe04a590), // Older manifests.
        None => return,
    };
    // SAFETY: prep checked the adjacent tables and the worker still holds their initializer.
    // Luau writes the 36 sizes and fills unset indices downwards from each size. Keep 129..135
    // and 705..719 in classes 12 and 31. The collector looks each page up by its block size.
    unsafe {
        let class = &mut *((sizes + 160) as *mut [u8; 1025]);
        let sizes = &mut *(sizes as *mut [u32; 40]);
        sizes[36..39].copy_from_slice(&[136, 720, 376]);
        class[135] = 12;
        class[136] = 36;
        class[719] = 31;
        class[720] = 37;
        class[376] = 38;
    }
    THREAD_CLASSES.store(true, Relaxed);
}

/// While the client loads its scripts, fit 51 Luau pages in mimalloc's 512 KiB
/// instead of 31 in 16 KiB slots. Use smaller pages where a few survivors
/// pin most of a page. Luau tracks and frees each page by its own size.
/// Leave single objects and later game page sizes alone.
unsafe extern "C-unwind" fn new_page(
    l: L,
    list: usize,
    size: u32,
    block: u32,
    count: u32,
) -> usize {
    type Page = unsafe extern "C-unwind" fn(L, usize, u32, u32, u32) -> usize;
    // SAFETY: prep identifies newpage and the 64-byte header used to compute capacity.
    let allocate: Page = unsafe { std::mem::transmute(NEW_PAGE.load(Acquire)) };
    if count > 1
        && block <= 1024
        && (crate::frame::test_settling() || LOADING.load(Relaxed) == global_of(l))
    {
        let n = match (list, block) {
            // One system page per group of threads or stacks. Raw blocks have an 8-byte prefix.
            (0, 392 | 728) | (1.., 136) if THREAD_CLASSES.load(Relaxed) => (4096 - 24 - 64) / block,
            (0, 392 | 776) => 5,
            (0, 840) => 4,
            // Keep the same 24 bytes free as the 16,360 and 32,744 byte pages.
            _ => (10 * 1024 - 24 - 64) / block,
        };
        unsafe { allocate(l, list, 64 + n * block, block, n) }
    } else {
        unsafe { allocate(l, list, size, block, count) }
    }
}

/// Verify the manifest's rules against the mapped host and redirect the `require` entry.
/// Runs on the bridge thread before the engine creates its first VM.
pub fn install(base: usize, rules: &Rules, release: [u8; 32]) -> Result<(), String> {
    let api = Api::resolve(base, rules)?;
    let slot = (base + rules.require_slot as usize) as *mut usize;
    // SAFETY: an aligned pointer slot inside the mapped host image, per the manifest.
    let held = unsafe { slot.read_volatile() };
    if held != base + rules.require as usize {
        return Err(format!(
            "require entry holds {:#x}, the manifest expects {:#x}",
            held - base,
            rules.require
        ));
    }
    let _ = API.set(api);
    if let Some(&rva) = rules.api.get("lua_gc") {
        // SAFETY: prep locates lua_gc through gcinfo in this engine.
        let _ = GC.set(unsafe { std::mem::transmute::<usize, Gc>(base + rva as usize) });
    }
    if let Some(&rva) = rules.api.get("Instance::canAddChild") {
        // SAFETY: the InsertObjectModel predicate located by prep for this image.
        let _ = CAN_ADD_CHILD
            .set(unsafe { std::mem::transmute::<usize, CanAddChild>(base + rva as usize) });
    }
    if let Some(&rva) = rules.api.get("DebugDisableOptimizedBytecode") {
        // SAFETY: the engine's flag byte located by prep for this image.
        let _ = PLAIN_BYTECODE.set(unsafe { AtomicBool::from_ptr((base + rva as usize) as _) });
    }
    // At level 1 a local that is always 10 is no variable: Watch does not list it and has nil for it.
    if let Some(&rva) = rules.api.get("level without optimization") {
        // SAFETY: the operand located by prep for this image, before a script is compiled.
        unsafe { crate::net::patch_code(base + rva as usize, &[0]) };
    }
    if let Some(&rva) = rules.api.get("ScriptContext::reload") {
        reload::install(base + rva as usize);
    }
    if let Some(&rva) = rules.api.get("InsertObjectUtils::defaults") {
        // SAFETY: the function located by prep for this image.
        let _ =
            NEW_OBJECT.set(unsafe { std::mem::transmute::<usize, NewObject>(base + rva as usize) });
    }
    let at = |name| rules.api.get(name).map(|&n| n as usize);
    if let (Some(lock), Some(unlock), Some(instance)) = (
        at("DataModel::lock"),
        at("DataModel::unlock"),
        at("DataModel::instance"),
    ) {
        // SAFETY: the engine's own pair located by prep for this image.
        let _ = HOLD.set(unsafe {
            Hold {
                lock: std::mem::transmute::<usize, Lock>(base + lock),
                unlock: std::mem::transmute::<usize, Unlock>(base + unlock),
                instance,
            }
        });
    }
    GLOBAL_OFFSET.store(rules.global_offset as usize, Relaxed);
    REQUIRE.store(held, Relaxed);
    CONTEXT.store(base + rules.context as usize, Relaxed);
    CONTEXT_FLAGS.store(rules.context_flags as usize, Relaxed);
    CONTEXT_BIT.store(rules.context_bit as usize, Relaxed);
    let _ = IDENTITY.set(rules.identity);
    let _ = THREAD_SCRIPT.set(rules.thread_script);
    LOADSTRING_GATE.store(rules.loadstring_gate as usize, Relaxed);
    CLIENT_GATE.store(rules.client_gate as usize, Relaxed);
    CLIENT_ALLOW.store(rules.client_allow as usize, Relaxed);
    PARENT_LOCK.store(rules.parent_lock as usize, Relaxed);
    GUI_ID.store(rules.gui_id.unwrap_or(0), Relaxed);
    UNSAVED.store(rules.unsaved.unwrap_or(0), Relaxed);
    if let Some([set, a, b, c, d]) = rules.unsaved_by {
        let own = [
            [a, b],
            [c, d],
            rules.insertion_hash.unwrap_or_default(),
            rules.serialize_place.unwrap_or_default(),
        ];
        let _ = BY_ITSELF.set(own.map(|[start, end]| base + start..base + end));
        static SET: AtomicUsize = AtomicUsize::new(0);
        // SAFETY: a function located by prep for this image, with its padding.
        unsafe { crate::frame::detour(base + set, 14, set_mark as *const () as usize, &SET) };
    }
    if let Some([at, n, saved, parent]) = rules.attributes {
        // SAFETY: prep found the signal and the engine's predicate for saved instances.
        let saved = unsafe { std::mem::transmute::<usize, IsSaved>(base + saved) };
        let _ = SAVED_INSTANCE.set((saved, parent));
        crate::forget::PARENT.store(parent, Relaxed);
        let hook = attribute_changed as *const () as usize;
        unsafe { crate::frame::detour(base + at, n, hook, &ATTRIBUTE_CHANGED) };
        if let Some([at, n]) = rules.reparent {
            let hook = reparent as *const () as usize;
            unsafe { crate::frame::detour(base + at, n, hook, &REPARENT) };
        }
    }
    if let Some(saver) = rules.saver {
        crate::worker::watch_saver(base, saver);
    }
    if let Some(test) = rules.server_test {
        crate::worker::watch_server_test(base, test);
    }
    if let Some(text) = rules.place_text {
        crate::place_text::install(base, text);
    }
    due_threads::install(base, rules.due_threads);
    last_threads::install(base, rules.leaving);
    hang_monitor::install(base, rules.hang_monitor);
    SELECTION_COLORS.store(rules.selection_colors.map_or(0, |at| base + at), Relaxed);
    if let Some(mouse) = rules.plugin_mouse {
        let [manager, dm, active, flag, deactivate, name] = mouse.map(|n| n as usize);
        let _ = PLUGIN_MOUSE.set([manager, dm, base + active, flag, base + deactivate, name]);
    }
    if let Some([at, n]) = rules.new_page
        && crate::headless::no_shell()
        && crate::speed::Speed::LuauPages.on()
    {
        let hook = new_page as *const () as usize;
        // SAFETY: the manifest's constructor and prologue, before any VM starts.
        unsafe { crate::frame::detour(base + at, n, hook, &NEW_PAGE) };
    }
    own_work::install(base, rules.own_work);
    own_work::hear_draws(base, &rules.draws);
    fonts::install(base, rules.fonts);
    members::install(base, rules.members);
    bytecode::install(
        base,
        rules.compile.filter(|_| rules.language.is_some()),
        release,
    );
    language::install(base, rules.language);
    log::install(base, rules.log);
    if let Some((ready, cancel)) = rules.cancel {
        let slot = base + ready as usize;
        // SAFETY: a method of the class, in the image's constant data.
        unsafe {
            let _ = CANCEL.set([*(slot as *const usize), base + cancel as usize]);
            crate::net::patch_code(slot, &(dialog_ready as *const () as usize).to_ne_bytes());
        }
    }
    let mut old = 0;
    // SAFETY: the slot stays inside one page of initialized data; protection is restored.
    unsafe {
        use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
        if VirtualProtect(slot as _, 8, PAGE_READWRITE, &mut old) == 0 {
            return Err("VirtualProtect on the require entry failed".into());
        }
        slot.write_volatile(require_hook as *const () as usize);
        VirtualProtect(slot as _, 8, old, &mut old);
    }
    line(format_args!(
        "luau: require entry redirected, {} api functions",
        rules.api.len()
    ));
    Ok(())
}

fn global_of(l: L) -> usize {
    // SAFETY: `l` is a live lua_State; the offset comes from lua_newthread's first load.
    unsafe { *((l as usize + GLOBAL_OFFSET.load(Relaxed)) as *const usize) }
}

static DIALOG_STUBBED: AtomicBool = AtomicBool::new(false);

unsafe extern "C-unwind" fn require_hook(l: L) -> c_int {
    let a = api();
    // One bootstrap per VM, marked in its own registry: VM addresses are reused.
    // SAFETY: on the engine thread that runs this VM, inside a plugin's require call.
    unsafe {
        let fresh = (a.getfield)(l, REGISTRY, c"renium".as_ptr()) == T_NIL;
        (a.settop)(l, -2);
        if fresh {
            (a.pushboolean)(l, 1);
            (a.setfield)(l, REGISTRY, c"renium".as_ptr());
            // The client before may have ended in its load.
            let _ = LOADING.compare_exchange(global_of(l), 0, Relaxed, Relaxed);
            bootstrap(l, global_of(l));
            #[cfg(feature = "oracle")]
            oracle::boot(l);
        }
        if login_page::VM.load(Relaxed) == global_of(l) {
            if login_page::take_over(l) {
                bootstrap(l, global_of(l));
            } else if (a.type_)(l, 1) == T_USERDATA {
                (a.getfield)(l, 1, c"Name".as_ptr());
                let flags = text(l, -1).as_deref() == Some("defineLuaFlags");
                (a.settop)(l, -2);
                if flags {
                    let results = require(l);
                    login_page::disable(l);
                    return results;
                }
            }
        }
        if EDIT_DM.load(Acquire) == 0 {
            let edit = EDIT_VM.load(Relaxed);
            if edit != 0 && global_of(l) == edit {
                capture_plugin_mouse(l);
            }
        }
        if !DIALOG_STUBBED.load(Relaxed)
            && STANDALONE.load(Relaxed) == global_of(l)
            && (a.type_)(l, 1) == T_USERDATA
        {
            (a.getfield)(l, 1, c"Name".as_ptr());
            let hit = text(l, -1).as_deref() == Some("recordDialogRequest");
            (a.settop)(l, -2);
            if hit {
                // dialog.luau's own recordDialogRequest: the shell draws the dialog.
                DIALOG_STUBBED.store(true, Relaxed);
                let top = (a.gettop)(l);
                let s = S(l);
                let handlers = s.field(REGISTRY, c"renium.lua");
                if s.kind(handlers) == T_TABLE
                    && s.kind(s.field(handlers, c"_recordDialogRequest")) == T_FUNCTION
                {
                    line(format_args!(
                        "luau: stubbed CancellableDialog recordDialogRequest"
                    ));
                    return 1;
                }
                (a.settop)(l, top);
            }
        }
    }
    collect_load(l);
    require(l)
}

fn require(l: L) -> c_int {
    let original: CFn = unsafe { std::mem::transmute(REQUIRE.load(Relaxed)) };
    // SAFETY: the engine's own require with the caller's arguments.
    unsafe { original(l) }
}

// The play VM already owns numeric offsets. Avoid JSON on every gesture frame.
unsafe extern "C-unwind" fn touch_event(l: L) -> c_int {
    let s = S(l);
    let points = (s.top() == 4).then(|| [[1, 2], [3, 4]].map(|xy| xy.map(|n| s.number(n) as f32)));
    send(0, renium_ipc::Message::TouchPositions(points));
    0
}

/// MultitouchEmulator/Bin/Common/setup runs once in the play client.
fn watch_touches(l: L) {
    let watched = run(l, |t| {
        compiled(S(t), include_str!("touch.luau"));
        unsafe { (api().pushcclosurek)(t, touch_event, c"renium".as_ptr(), 0, std::ptr::null()) };
        unsafe { (api().call)(t, 1, 0) };
    });
    let vm = global_of(l);
    match watched {
        Ok(()) => line(format_args!("luau: touches watched in vm {vm:#x}")),
        Err(e) => line(format_args!("luau: touches not watched: {e}")),
    }
}

// ---------------------------------------------------------------------------------------
// Protected execution and stack helpers.

// The closure travels on the new thread's own stack. The engine runs a job on a fiber that
// it may move to another worker thread at any engine call, so nothing here may be kept in
// thread-local storage across one.
unsafe extern "C-unwind" fn trampoline(t: L) -> c_int {
    let a = api();
    // SAFETY: `run` passed the address of its live closure reference as the only argument
    // and keeps it alive for the duration of the resume.
    unsafe {
        let body = (a.tonumberx)(t, 1, std::ptr::null_mut()) as usize as *mut &mut dyn FnMut(L);
        (a.settop)(t, 0);
        (*body)(t);
    }
    0
}

/// Run `body` on a new thread of `l` and return the Luau error, if any.
fn run(l: L, mut body: impl FnMut(L)) -> Result<(), String> {
    let a = api();
    let mut erased: &mut dyn FnMut(L) = &mut body;
    unsafe {
        let top = (a.gettop)(l);
        let t = (a.newthread)(l);
        (a.pushcclosurek)(t, trampoline, c"renium".as_ptr(), 0, std::ptr::null());
        // A user-mode address is exact in a double.
        (a.pushnumber)(t, (&raw mut erased) as usize as f64);
        let status = (a.resume)(t, l, 1);
        let result = match status {
            0 => Ok(()),
            1 => Err("the engine call yielded".into()),
            _ => Err(text(t, -1).unwrap_or_else(|| format!("Luau status {status}"))),
        };
        (a.settop)(l, top);
        result
    }
}

// Bin/defineLuaFlags runs once before main. A flag Studio already registered
// must still be read through GetFastFlag.
fn define_flag(l: L, name: &str) {
    let _ = run(l, |t| {
        let s = S(t);
        s.method(s.global(c"game"), c"DefineFastFlag", 0, |s| {
            s.str(name);
            unsafe { (api().pushboolean)(t, 0) };
            2
        });
    });
}

/// Internal plugins check both Studio permission and their default-off flag.
fn internal_tool_allowed(l: L, name: &str, initialize: bool) -> bool {
    if initialize {
        define_flag(l, name);
    }
    let mut enabled = false;
    let _ = run(l, |t| {
        let s = S(t);
        let internal = s.method(
            s.service(c"StudioService"),
            c"HasInternalPermission",
            1,
            |_| 0,
        );
        if unsafe { (api().toboolean)(t, internal) } != 0 {
            let flag = s.method(s.global(c"game"), c"GetFastFlag", 1, |s| {
                s.str(name);
                1
            });
            enabled = unsafe { (api().toboolean)(t, flag) } != 0;
        }
    });
    enabled
}

/// The string at `idx`, without converting numbers in place.
fn text(l: L, idx: c_int) -> Option<String> {
    let a = api();
    unsafe {
        if (a.type_)(l, idx) != T_STRING {
            return None;
        }
        let mut len = 0;
        let s = (a.tolstring)(l, idx, &mut len);
        Some(String::from_utf8_lossy(std::slice::from_raw_parts(s as *const u8, len)).into_owned())
    }
}

/// Stack operations on one Luau thread. Indices are absolute.
#[derive(Clone, Copy)]
struct S(L);

impl S {
    fn top(self) -> c_int {
        unsafe { (api().gettop)(self.0) }
    }
    fn truncate(self, n: c_int) {
        unsafe { (api().settop)(self.0, n) }
    }
    fn pop(self, n: c_int) {
        unsafe { (api().settop)(self.0, -n - 1) }
    }
    fn str(self, s: &str) -> c_int {
        unsafe { (api().pushlstring)(self.0, s.as_ptr() as _, s.len()) };
        self.top()
    }
    fn num(self, n: f64) -> c_int {
        unsafe { (api().pushnumber)(self.0, n) };
        self.top()
    }
    fn int(self, n: i64) -> c_int {
        match c_int::try_from(n) {
            Ok(i) => unsafe { (api().pushinteger)(self.0, i) },
            Err(_) => unsafe { (api().pushnumber)(self.0, n as f64) },
        }
        self.top()
    }
    fn dup(self, idx: c_int) -> c_int {
        unsafe { (api().pushvalue)(self.0, idx) };
        self.top()
    }
    fn global(self, name: &CStr) -> c_int {
        unsafe { (api().getfield)(self.0, GLOBALS, name.as_ptr()) };
        self.top()
    }
    fn field(self, obj: c_int, name: &CStr) -> c_int {
        unsafe { (api().getfield)(self.0, obj, name.as_ptr()) };
        self.top()
    }
    fn set(self, obj: c_int, name: &CStr) {
        unsafe { (api().setfield)(self.0, obj, name.as_ptr()) }
    }
    fn kind(self, idx: c_int) -> c_int {
        unsafe { (api().type_)(self.0, idx) }
    }
    fn text(self, idx: c_int) -> Option<String> {
        text(self.0, idx)
    }
    fn number(self, idx: c_int) -> f64 {
        unsafe { (api().tonumberx)(self.0, idx, std::ptr::null_mut()) }
    }
    /// `obj:name(args...)` with `nret` results; `args` pushes the arguments.
    fn method(self, obj: c_int, name: &CStr, nret: c_int, args: impl FnOnce(S) -> c_int) -> c_int {
        self.field(obj, name);
        self.dup(obj);
        let n = args(self);
        unsafe { (api().call)(self.0, n + 1, nret) };
        self.top()
    }
    /// `f(args...)` for the global table path `module.func`.
    fn call_global(
        self,
        module: &CStr,
        func: &CStr,
        nret: c_int,
        args: impl FnOnce(S) -> c_int,
    ) -> c_int {
        let m = self.global(module);
        self.field(m, func);
        let n = args(self);
        unsafe { (api().call)(self.0, n, nret) };
        self.top()
    }
    fn service(self, name: &CStr) -> c_int {
        let game = self.global(c"game");
        self.method(game, c"GetService", 1, |s| {
            unsafe { (api().pushlstring)(s.0, name.as_ptr(), name.count_bytes()) };
            1
        })
    }
}

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap()
}

fn with_cstr<R>(s: &str, f: impl FnOnce(&CStr) -> R) -> R {
    let raw = s.as_bytes();
    if raw.len() < 128 && !raw.contains(&0) {
        let mut buf = [0u8; 128];
        buf[..raw.len()].copy_from_slice(raw);
        // SAFETY: `raw` contains no NUL bytes and `buf[raw.len()]` is 0.
        let c = unsafe { CStr::from_bytes_with_nul_unchecked(&buf[..=raw.len()]) };
        f(c)
    } else {
        f(&cstr(s))
    }
}

struct PackedInstance {
    id: u64,
    parent: u64,
    index: u32,
    class: (u32, u32),
    name: (u32, u32),
    has_children: bool,
}

impl PackedInstance {
    fn wire<'a>(&self, text: &'a str) -> renium_ipc::Instance<'a> {
        renium_ipc::Instance {
            id: self.id,
            parent: self.parent,
            index: self.index,
            class: &text[self.class.0 as usize..self.class.1 as usize],
            name: &text[self.name.0 as usize..self.name.1 as usize],
            has_children: self.has_children,
        }
    }
}

/// Packs the instance on top of the stack and its ancestors below the first one the shell knows,
/// as trackAncestry does, parent first.
fn pack_path(
    s: S,
    [ids, objs, ann, open]: [c_int; 4],
    paths: &mut Vec<PackedInstance>,
    text: &mut String,
) {
    let (inst, start) = (s.top(), paths.len());
    while announced(s, ann, inst).is_none() {
        let parent = s.field(inst, c"Parent");
        if s.kind(parent) == T_NIL {
            break;
        }
        let parent = id_of_with(s, ids, objs, parent);
        paths.push(PackedInstance {
            id: id_of_with(s, ids, objs, inst),
            parent,
            // Append until a Children page supplies the sibling index.
            index: u32::MAX,
            has_children: paths.len() != start || has_children(s, inst, open),
            class: push_text(s, s.field(inst, c"ClassName"), text),
            name: push_text(s, s.field(inst, c"Name"), text),
        });
        announce(s, ann, inst, Some(parent));
        // Keep the VM stack flat even for deeply nested models.
        s.truncate(inst - 1);
        instance_with(s, objs, parent);
    }
    paths[start..].reverse();
}

/// Packs the paths of the instances that rows of Properties name.
fn pack_references<'a>(
    s: S,
    values: impl Iterator<Item = &'a Value>,
    paths: &mut Vec<PackedInstance>,
    text: &mut String,
) {
    let base = s.top();
    let game = s.global(c"game");
    let tables = [c"renium.ids", c"renium.objs", c"renium.ann", c"renium.open"]
        .map(|k| s.field(REGISTRY, k));
    for value in values {
        if let Value::Ref(id) = value
            && let Some(inst) = lookup_instance(s, tables[1], *id, true)
        {
            let in_game = s.method(inst, c"IsDescendantOf", 1, |s| {
                s.dup(game);
                1
            });
            let in_game = unsafe { (api().toboolean)(s.0, in_game) } != 0;
            s.truncate(inst);
            if in_game {
                pack_path(s, tables, paths, text);
            } else if id_of_with(s, tables[0], tables[1], game) != *id {
                // Outside the tree, like one that was deleted: its cell still names it.
                paths.push(PackedInstance {
                    id: *id,
                    parent: 0,
                    index: u32::MAX,
                    has_children: false,
                    class: push_text(s, s.field(inst, c"ClassName"), text),
                    name: push_text(s, s.field(inst, c"Name"), text),
                });
            }
        }
        s.truncate(tables[3]);
    }
    s.truncate(base);
}

fn send_references<'a>(l: L, mut values: impl Iterator<Item = &'a Value>) {
    let (mut paths, mut text) = (Vec::new(), String::new());
    let _ = run(l, |t| {
        pack_references(S(t), &mut values, &mut paths, &mut text)
    });
    send_paths(0, &paths, &text);
}

fn send_paths(request: u64, paths: &[PackedInstance], text: &str) {
    let mut chunks = paths.chunks(PAGE);
    while let Some(chunk) = chunks.next() {
        let wire: Vec<_> = chunk.iter().map(|p| p.wire(text)).collect();
        send(
            request,
            renium_ipc::Message::ExplorerAncestry {
                items: wire.as_slice().into(),
                last: chunks.len() == 0,
            },
        );
    }
}

fn push_text(s: S, idx: c_int, buf: &mut String) -> (u32, u32) {
    let start = buf.len() as u32;
    if s.kind(idx) == T_STRING {
        let raw = bytes(s, idx);
        match std::str::from_utf8(raw) {
            Ok(valid) => buf.push_str(valid),
            Err(_) => buf.push_str(&String::from_utf8_lossy(raw)),
        }
    }
    (start, buf.len() as u32)
}

// ---------------------------------------------------------------------------------------
// Sessions, commands and replies.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Standalone = 0,
    Edit = 1,
    /// A Play or Run DataModel: output, play state and live collections.
    Play = 2,
    /// Jobs bound to the Play Solo client even while the server is on view.
    PlayClient = 3,
    /// The same for its server.
    PlayServer = 4,
}

#[derive(Debug)]
pub enum Value {
    Nil,
    Bool(bool),
    Integer(i64),
    Number(f64),
    Text(String),
    Vector3([f32; 3]),
    CFrame([f32; 12]),
    Ref(u64),
    Bytes(Vec<u8>),
    Color3([f32; 3]),
    Enum { enum_type: String, name: String },
    UDim2([f32; 4]),
    Typed { kind: String, text: String },
}

impl Value {
    pub fn owned(v: &renium_ipc::Value<'_>) -> Self {
        use renium_ipc::Value as V;
        match *v {
            V::Nil => Self::Nil,
            V::Bool(b) => Self::Bool(b),
            V::Integer(i) => Self::Integer(i),
            V::Number(n) => Self::Number(n),
            V::Text(t) => Self::Text(t.into()),
            V::Vector3(v) => Self::Vector3(v),
            V::CFrame(c) => Self::CFrame(c),
            V::Ref(r) => Self::Ref(r),
            V::Bytes(b) => Self::Bytes(b.into()),
            V::Color3(c) => Self::Color3(c),
            V::Enum { enum_type, name } => Self::Enum {
                enum_type: enum_type.into(),
                name: name.into(),
            },
            V::UDim2(u) => Self::UDim2(u),
            V::Typed { kind, text } => Self::Typed {
                kind: kind.into(),
                text: text.into(),
            },
        }
    }

    fn wire(&self) -> renium_ipc::Value<'_> {
        use renium_ipc::Value as V;
        match self {
            Self::Nil => V::Nil,
            Self::Bool(b) => V::Bool(*b),
            Self::Integer(i) => V::Integer(*i),
            Self::Number(n) => V::Number(*n),
            Self::Text(t) => V::Text(t),
            Self::Vector3(v) => V::Vector3(*v),
            Self::CFrame(c) => V::CFrame(*c),
            Self::Ref(r) => V::Ref(*r),
            Self::Bytes(b) => V::Bytes(b),
            Self::Color3(c) => V::Color3(*c),
            Self::Enum { enum_type, name } => V::Enum { enum_type, name },
            Self::UDim2(u) => V::UDim2(*u),
            Self::Typed { kind, text } => V::Typed { kind, text },
        }
    }
}

#[derive(Debug)]
pub enum Edit {
    NamedValue(u64, String, Value),
    RigLabel {
        descriptor: u64,
        label: String,
        value: renium_ipc::RigValue,
    },
    AnimationGraph {
        graph: u64,
        changes: Vec<renium_ipc::GraphChange>,
    },
    Path2D {
        id: u64,
        points: Vec<[[f32; 4]; 3]>,
        closed: bool,
    },
    Attribute {
        id: u64,
        name: String,
        value: Value,
    },
    Tag {
        id: u64,
        name: String,
        present: bool,
    },
    Set {
        id: u64,
        name: String,
        value: Value,
    },
    Create {
        parent: u64,
        class: String,
        name: Option<String>,
        select: bool,
        /// Give it what Studio gives an object inserted by hand.
        insert: bool,
    },
    Move {
        id: u64,
        parent: u64,
    },
    Delete(u64),
    ClearModelPivot(u64),
    PivotTo {
        id: u64,
        cframe: [f32; 12],
        scale: Option<f32>,
    },
    Reset {
        id: u64,
        name: String,
    },
}

mod start_page;
mod tutorial_links;

#[derive(Debug)]
pub enum Job {
    ActivityLink(u64, String),
    ActivityWatch(u64, bool),
    Inbox(renium_ipc::InboxCommand),
    RigMappings(renium_ipc::RigQuery),
    ReadAnimationClip(u64, String),
    StartPage,
    StartPageFind(String, Vec<String>),
    TeamCreate(renium_ipc::TeamCommand),
    Template(u64, u64),
    /// A StartPageService tutorial method: startTutorial, or a setter given `true`.
    Tutorial(&'static CStr),
    /// `tour_play.luau` in the play client.
    TourPlay,
    /// `looks.luau` for the players who look like this user.
    Looks(u64),
    HardReload(u64),
    /// Reload Script in one DataModel: the script's GUID and its text.
    Restart(Kind, String, String),
    PublishAs(renium_ipc::PublishAs),
    Emulate(renium_ipc::emulation::Request),
    RestoreQuality,
    Hierarchy(Vec<u64>),
    ExplorerPath(u64),
    DropExplorerSelection(u64),
    InsertRecommendations(u64, Vec<String>),
    ObjectMembers(String),
    RenameExplorerInstance(u64, String),
    ExplorerFilter(String, Vec<u64>, renium_ipc::ExplorerSearch),
    StopExplorerFilter,
    Children {
        parent: u64,
        cursor: u64,
    },
    Properties {
        id: u64,
        cursor: u64,
        inspect: bool,
    },
    Transaction {
        label: String,
        edits: Vec<Edit>,
        drag: bool,
        phase: Option<renium_ipc::PropertyPhase>,
    },
    Undo,
    Redo,
    AutoSetup(Option<Box<renium_ipc::AvatarSetup>>),
    AvatarViewport(Option<Box<renium_ipc::AvatarViewport>>),
    AvatarSave(Vec<renium_ipc::AvatarAsset>, bool),
    AvatarValidation(u64, bool),
    PlaceAvatarPreviews(i32),
    PlaceSecurity(u64, renium_ipc::PlaceSecurity),
    ExportAccessories(renium_ipc::AccessoryExport),
    DynamicHead(renium_ipc::DynamicHeadRequest),
    CageMesh(renium_ipc::CageMeshAction),
    FitAccessory(renium_ipc::AccessoryFit),
    TestAvatarSetup(Option<u64>),
    ImportAvatar(renium_ipc::AvatarImport),
    Camera {
        transform: [f32; 12],
        fov: f32,
        focus: [f32; 3],
    },
    /// The document is still open after the engine's close: discard it, once it has taken this many
    /// more steps.
    Abandon(u32),
    Pick {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        mode: renium_ipc::PickMode,
        tutorial: Option<renium_ipc::TutorialPick>,
    },
    Select(Vec<u64>),
    SelectPrinted(u32),
    InspectSelection(Vec<u64>, bool),
    QueryCamera,
    ToggleProjection,
    DeselectAudio(Vec<u64>),
    DragSelect(renium_ipc::SelectionDrag),
    FrameAudioSources,
    QueryAudioWheel(renium_ipc::AudioWheel),
    Weld(&'static str),
    QueryViewport {
        audio: bool,
        inactive: bool,
    },
    BoxSelect {
        origin: [f32; 3],
        planes: [[f32; 4]; 4],
        extend: Vec<u64>,
        alt: bool,
    },
    Bounds(Vec<u64>),
    Search {
        query: String,
        limit: u32,
    },
    /// Start a multi-client test with this many clients.
    Server(u8),
    Collections(String, renium_ipc::CollectionAction),
    PickMaterial(renium_ipc::materials::Material),
    TextureViewer(renium_ipc::materials::ViewerRequest),
    InstanceCount,
    PlayInput {
        events: String,
        panel: String,
    },
    FocusTexture(Vec<u64>, String),
    /// A `backend.luau` service with JSON arguments and raw bytes.
    Lua {
        name: &'static str,
        args: String,
        raw: Raw,
    },
    /// With the number of Cancels it was asked after (`KEPT`).
    Close(u64),
    DeactivatePlugin(String),
    Drag {
        label: String,
        op: renium_ipc::DragOp,
    },
    /// `renium_ipc::Message::Handles`, drawn by `handlers._handles`.
    Handles(Vec<f32>),
    CancelDrag(AfterDrag),
    /// What has to come after the jobs before it.
    After(AfterDrag),
    /// `bytecode::ahead`.
    CompileScripts(usize),
}

pub struct AfterDrag(pub Box<dyn FnOnce() + Send>);

impl std::fmt::Debug for AfterDrag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AfterDrag")
    }
}

static DRAG_ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn drag_active() -> bool {
    DRAG_ACTIVE.load(Acquire)
}

/// Bytes a service takes beside its JSON arguments, traced by length only.
pub struct Raw(pub Vec<u8>);

impl std::fmt::Debug for Raw {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} bytes", self.0.len())
    }
}

impl Job {
    /// Collections belong to the simulation. A child process uses its own
    /// test DataModel as the document, so its edit queue already targets it.
    pub fn kind(&self) -> Kind {
        match self {
            Job::Inbox(_)
            | Job::StartPage
            | Job::StartPageFind(..)
            | Job::Template(..)
            | Job::Tutorial(_) => Kind::Standalone,
            Job::Lua {
                name: "accounts" | "cloud" | "plugin",
                ..
            } if DOCUMENT.load(Relaxed) == 0 => Kind::Standalone,
            Job::Lua {
                name: "inspect" | "step",
                ..
            } => Kind::Standalone,
            // Headless place tools use the open document's Studio components.
            Job::Lua { name: "mcp", .. }
                if crate::headless::no_shell() && DOCUMENT.load(Relaxed) != 0 =>
            {
                Kind::Edit
            }
            // The dialog bridge, settings() and the Start Page's MCP tab are application-wide:
            // the standalone session serves them.
            Job::Lua {
                name:
                    "creatorConfig" | "dialog" | "footer" | "studioSettings" | "cancellableDialog"
                    | "mcp" | "moderationDialog" | "moderationEvidence" | "collaborationJoin"
                    | "quickSignIn",
                ..
            } => Kind::Standalone,
            // In a test's own process only the start page has Studio's components. The panels of
            // its plugins are its game's.
            Job::Lua {
                name: "controller", ..
            } if crate::headless::tested() => Kind::Standalone,
            Job::Lua {
                name: "plugin",
                args,
                ..
            } if crate::headless::tested() => {
                if args.contains(r#""op":"buttons""#) {
                    Kind::Standalone
                } else {
                    Kind::Edit
                }
            }
            Job::Lua { name: "run", .. } | Job::InstanceCount | Job::PlayInput { .. }
                if FOCUS.load(Acquire) != 0 =>
            {
                Kind::Play
            }
            Job::Lua {
                name: "testScript" | "_panels",
                ..
            } => Kind::Play,
            // What the window is about is in the DataModel that opened it.
            Job::Lua {
                name: "assetConfig",
                args,
                ..
            } if !args.contains(r#""op":"edit""#) => asset_window(),
            // A panel of the test on view, "play_…" or "pserv_…".
            Job::Lua {
                name: "plugin",
                args,
                ..
            } if args.contains(r#"{"id":"p"#) => Kind::Play,
            // What a character of the test plays of the graph in the Graph Editor.
            Job::Lua {
                name: "animation",
                args,
                ..
            } if SHOWN.load(Acquire) != 0 && args.starts_with(r#"{"action":"graphPlayed""#) => {
                Kind::Play
            }
            Job::Camera { .. } | Job::QueryCamera | Job::ToggleProjection if server_on_view() => {
                Kind::Play
            }
            // The shell reads scripts from the place, also during a test, so what it replaces in
            // them goes there.
            Job::Transaction { edits, .. } if matches!(&edits[..], [Edit::Set { name, .. }, ..] if name == "Source") => {
                Kind::Edit
            }
            // The jobs on the instances of the DataModel the shell shows, which a test's
            // serves, as Studio's panels show the test DataModel on view. Every other job
            // stays with the edit document: none of these writes to disk, the cloud or the
            // account.
            Job::Hierarchy(_)
            | Job::ExplorerPath(_)
            | Job::DropExplorerSelection(_)
            | Job::InsertRecommendations(..)
            | Job::RenameExplorerInstance(..)
            | Job::ExplorerFilter(..)
            | Job::StopExplorerFilter
            | Job::Children { .. }
            | Job::Properties { .. }
            | Job::InspectSelection(..)
            | Job::Transaction { .. }
            | Job::Undo
            | Job::Redo
            | Job::Pick { .. }
            | Job::Select(_)
            | Job::SelectPrinted(_)
            | Job::BoxSelect { .. }
            | Job::Weld(_)
            | Job::DragSelect(_)
            | Job::Bounds(_)
            | Job::Search { .. }
            | Job::Drag { .. }
            | Job::QueryAudioWheel(_)
            | Job::QueryViewport { .. }
            | Job::DeselectAudio(_)
            | Job::FrameAudioSources
            | Job::Handles(_)
            | Job::Lua {
                name: "annotationPlayNotes",
                ..
            }
            | Job::Lua {
                name:
                    "insert" | "modeling" | "propertyChoices" | "propertyPlayback" | "readTags"
                    | "editTags" | "styles" | "editStyles" | "guiHits" | "guiLayout" | "guiOcclusion"
                    | "editGuiText" | "sliceSource" | "setSliceCenter" | "audioMonitor"
                    | "discoverAudio" | "openAudioCurve" | "editAudioCurve" | "openDynamics"
                    | "audioAction" | "openPlayer" | "editPlayer" | "editDynamics" | "openEqualizer"
                    | "equalizer" | "watchExplorerRows" | "explorerMenu" | "sceneMonitor" | "inputs",
                ..
            } if SHOWN.load(Acquire) != 0 => Kind::Play,
            Job::Collections(..) | Job::TourPlay
                if !crate::LAUNCH.get().is_some_and(|l| l.role.is_some()) =>
            {
                Kind::Play
            }
            Job::Looks(_) if !crate::headless::tested() => Kind::PlayServer,
            Job::HardReload(_) => Kind::Standalone,
            Job::Restart(kind, ..) => *kind,
            Job::Emulate(renium_ipc::emulation::Request::Rodux(_))
                if matches!(
                    play_state(),
                    renium_ipc::PlayState::Running(
                        renium_ipc::PlayMode::Solo | renium_ipc::PlayMode::Here
                    )
                ) && !crate::LAUNCH.get().is_some_and(|l| l.role.is_some()) =>
            {
                Kind::PlayClient
            }
            Job::Emulate(
                renium_ipc::emulation::Request::Start { .. }
                | renium_ipc::emulation::Request::Stop { .. },
            ) => Kind::Play,
            _ => Kind::Edit,
        }
    }
}

/// Open `path` once the start page and the fonts needed by document plugins are ready.
/// The next document session answers `request` with `DocumentOpened`.
pub fn open(request: u64, path: &str) -> Result<(), String> {
    OPEN_REQUEST.store(request, Relaxed);
    OPENING.store(0, Relaxed);
    *PATH.lock().unwrap() = Some(path.to_owned());
    let mut pending = PENDING_OPEN.lock().unwrap();
    if crate::signin::signed_out() {
        // The shell asks again after the sign-in.
        return Ok(());
    }
    if CAN_OPEN.load(Acquire) {
        if DOCUMENT.load(Relaxed) != 0 {
            *pending = Some(path.to_owned());
            drop(pending);
            trigger_place_close()?;
            std::thread::spawn(move || {
                let started = std::time::Instant::now();
                let mut guard = PENDING_OPEN.lock().unwrap();
                while guard.is_some() && OPEN_REQUEST.load(Relaxed) == request {
                    let Some(rem) =
                        std::time::Duration::from_secs(30).checked_sub(started.elapsed())
                    else {
                        break;
                    };
                    let (g, to) = OPEN_CLOSED
                        .wait_timeout(guard, rem.min(std::time::Duration::from_millis(500)))
                        .unwrap();
                    guard = g;
                    if to.timed_out() && guard.is_some() && OPEN_REQUEST.load(Relaxed) == request {
                        drop(guard);
                        let _ = trigger_place_close();
                        guard = PENDING_OPEN.lock().unwrap();
                    }
                }
            });
            return Ok(());
        }
        drop(pending);
        crate::frame::wake();
        return post_open(path);
    }
    *pending = Some(path.to_owned());
    Ok(())
}

/// Two methods of the engine's manager of the dialog of a loading place: the one that hears when the
/// plugin with the dialog is ready, and the one that asks for the end of the loading.
static CANCEL: OnceLock<[usize; 2]> = OnceLock::new();
static CANCELS: AtomicUsize = AtomicUsize::new(0);
static CANCELLED: AtomicBool = AtomicBool::new(false);

type DialogMethod = unsafe extern "C-unwind" fn(usize, *mut u64) -> usize;

/// `CANCEL[0]`: dialog.luau stands for that plugin. Whose method it is, `cancel_opening` needs.
unsafe extern "C-unwind" fn dialog_ready(manager: usize, done: *mut u64) -> usize {
    CANCELS.store(manager, Release);
    unsafe { std::mem::transmute::<usize, DialogMethod>(CANCEL.get().unwrap()[0])(manager, done) }
}

/// Cancel in the dialog of a loading place. While the engine reads the place, the DataModel in which
/// Studio's plugin would call this does not step. The manager has a lock of its own.
pub fn cancel_opening() {
    if !matches!(OPENING.load(Relaxed), 1 | 4 | 5) {
        return;
    }
    CANCELLED.store(true, Release);
    let manager = CANCELS.load(Acquire);
    if manager == 0 {
        return;
    }
    // Whoever waits for the end is told on this thread.
    std::thread::spawn(move || {
        let mut done = [0u64; 8];
        let cancel = CANCEL.get().unwrap()[1];
        // SAFETY: a method of the manager, which lives as long as the engine.
        unsafe { std::mem::transmute::<usize, DialogMethod>(cancel)(manager, done.as_mut_ptr()) };
        line(format_args!("opening: cancelled"));
    });
}

/// Studio shows progress (1), the place may have failed to open (2), a box says why (3). The box can
/// overtake the end of the progress: it is open (4) or answered (5) while the progress still shows.
static OPENING: AtomicU8 = AtomicU8::new(0);

/// `sure`: the engine no longer lets itself be cancelled, so the place comes.
pub fn opening_progress(shown: bool, sure: bool) {
    static BEGAN: AtomicU64 = AtomicU64::new(0);
    let was = OPENING.try_update(Relaxed, Relaxed, |now| match now {
        4 | 5 if shown => None,
        _ if shown => Some(1),
        1 | 4 | 5 if sure => Some(0),
        1 => Some(2),
        4 => Some(3),
        5 => Some(0),
        _ => None,
    });
    if shown {
        if was.is_ok_and(|was| was != 1) {
            BEGAN.store(crate::fs::log_size(), Relaxed);
        }
    } else if (CANCELLED.swap(false, AcqRel) || was == Ok(5)) && !sure {
        not_opened();
    } else if was == Ok(1) && !sure {
        std::thread::spawn(|| refused(BEGAN.load(Relaxed)));
    }
}

/// Studio has no box for some of its reasons, as where Roblox first wants an age check, which is a
/// dialog of its own. They are in its log, from `began` on.
fn refused(began: u64) {
    for _ in 0..40 {
        std::thread::sleep(std::time::Duration::from_millis(250));
        if OPENING.load(Relaxed) != 2 {
            return;
        }
        if crate::fs::place_failure(began).is_none() {
            continue;
        }
        // Its box would come right behind.
        std::thread::sleep(std::time::Duration::from_secs(1));
        if let Some(why) = crate::fs::place_failure(began)
            && (OPENING.compare_exchange(2, 0, Relaxed, Relaxed)).is_ok()
        {
            fail(0, &why);
            not_opened();
        }
        return;
    }
}

/// Studio shows its Start Page then.
fn not_opened() {
    OPENING.store(0, Relaxed);
    if DOCUMENT.load(Relaxed) != 0 {
        let _ = crate::qt::on_main(leave_place);
        return;
    }
    OPEN_REQUEST.store(0, Relaxed);
    *PATH.lock().unwrap() = None;
    submit(0, Job::StartPage);
}

/// The engine closed the place itself, to open it again as with Team Create, and has no other.
fn place_gone() -> bool {
    !crate::qt::enabled("placeCloseAction")
}

fn leave_place() {
    if place_gone() {
        on_place_closed();
    }
}

/// The engine removed the lock of a place's file. It does so before the box that says why the
/// place does not open, also in a Studio whose progress we do not see.
pub fn place_let_go(file: &str) {
    if OPENING.load(Relaxed) == 0
        && DOCUMENT.load(Relaxed) == 0
        && let Ok(path) = PATH.try_lock()
        && let Some(path) = path.as_deref()
        && file.trim_start_matches(r"\\?\").eq_ignore_ascii_case(path)
    {
        let _ = OPENING.compare_exchange(0, 2, Relaxed, Relaxed);
    }
}

/// Main thread.
pub fn box_shown() {
    if DOCUMENT.load(Relaxed) == 0 || place_gone() {
        let _ = OPENING.try_update(Relaxed, Relaxed, |now| match now {
            1 | 5 => Some(4),
            2 => Some(3),
            _ => None,
        });
    }
}

/// A box was answered, perhaps one about a place that did not open.
pub fn box_answered(again: bool) {
    let was = OPENING.try_update(Relaxed, Relaxed, |now| match now {
        4 => Some(if again { 1 } else { 5 }),
        3 if !again => Some(0),
        _ => None,
    });
    if was == Ok(3) {
        not_opened();
    }
}

/// The engine asks for a login first.
pub fn forget_open() {
    *PENDING_OPEN.lock().unwrap() = None;
}

fn trigger_place_close() -> Result<(), String> {
    crate::frame::wake();
    crate::qt::on_main(|| {
        if PENDING_OPEN.lock().unwrap().is_none() {
            return;
        }
        let closing = crate::qt::when("placeCloseAction", false, on_place_closed)
            .and_then(|()| crate::qt::trigger("placeCloseAction"));
        if closing.is_err() {
            on_place_closed();
        }
    })
}

/// Studio frees these with their place. It also closes and opens one by itself, as when Team Create
/// goes on or off, and `on_place_closed` hears nothing of that.
fn forget_document() {
    EDIT_DM.store(0, Release);
    MOUSE_OWNER.store(0, Relaxed);
}

fn on_place_closed() {
    // Studio disables the action for a server test too, long after a close was given up.
    if play_state() != renium_ipc::PlayState::Stopped {
        return;
    }
    crate::worker::place_closed();
    crate::frame::on_place_closed();
    crate::closing::forget_test();
    hot_module::cancel();
    retire_vm(&EDIT_VM);
    images::clear();
    clear_queue(Kind::Edit);
    forget_changes();
    DIRTY.store(CLEAN, Relaxed);
    WRITES.store(false, Relaxed);
    PUBLISHING.store(false, Relaxed);
    PENDING.store(false, Relaxed);
    REPLIES.lock().unwrap().clear();
    DEFERRED.store(false, Release);
    crate::frame::set_plugins(false);
    own_work::reset();
    forget_document();
    let path = PENDING_OPEN.lock().unwrap().take();
    OPEN_CLOSED.notify_all();
    stepping(false);
    let _ = crate::qt::on_main(move || {
        // Qt does it when Studio ends, which our engine does not live to see: what was copied
        // here can still be pasted in another window.
        // SAFETY: the Qt thread owns OLE's clipboard here.
        unsafe { windows_sys::Win32::System::Ole::OleFlushClipboard() };
        if path.is_none() {
            let exit = EXIT.swap(0, Relaxed);
            if exit != 0 {
                crate::frame::shutdown();
                *PATH.lock().unwrap() = None;
                DOCUMENT.store(0, Relaxed);
                REVISION.store(0, Relaxed);
                PENDING.store(false, Relaxed);
                send(exit, renium_ipc::Message::PlaceClosed);
                return;
            }
        }
        crate::qt::reap_closed_widgets();
        crate::plugins::bump_collect();
        crate::frame::purge_commit_now();
        crate::holes::make_way();
        crate::frame::wake();
        let Some(path) = path else {
            // Studio shows its Start Page in the same process; Exit ends without it.
            *PATH.lock().unwrap() = None;
            DOCUMENT.store(0, Relaxed);
            REVISION.store(0, Relaxed);
            PENDING.store(false, Relaxed);
            submit(0, Job::StartPage);
            return;
        };
        if let Err(e) = post_open(&path) {
            fail(OPEN_REQUEST.swap(0, Relaxed), &e);
        }
    });
}

/// The request of an Exit's close, answered with `PlaceClosed` instead of the Start Page.
static EXIT: AtomicU64 = AtomicU64::new(0);

pub fn place_open() -> bool {
    DOCUMENT.load(Relaxed) != 0
}

/// How often "Save changes?" was answered with Cancel.
static KEPT: AtomicU64 = AtomicU64::new(0);

/// SystemMenu.xml placeCloseAction. PlaceCloseSaveDecisionHandler asks about the DataModel's
/// own unsaved changes through DialogManagerUIBridge; Cancel leaves the place open. An Exit
/// ends once the place has closed: the engine's fileExitAction, with the place still open,
/// stalls in the standalone DataModel's teardown while the frontend is connected.
pub fn close(request: u64, exit: bool) -> Result<(), String> {
    if DOCUMENT.load(Relaxed) == 0 || play_state() != renium_ipc::PlayState::Stopped {
        return Err("the engine cannot close the place now".into());
    }
    EXIT.store(if exit { request } else { 0 }, Relaxed);
    // The standalone VM publishes the prompt only while the engine steps.
    stepping(true);
    // Behind every change that is still on its way into the place. A game that saves in its last
    // moment holds nothing up here: Studio asks its question at once and closes behind the game.
    submit(request, Job::Close(KEPT.load(Relaxed)));
    Ok(())
}

fn close_now(request: u64, kept: u64) {
    // X pressed twice: the second waits here behind the question, and Cancel answered both.
    if KEPT.load(Relaxed) != kept {
        stepping(false);
        return;
    }
    let closing = crate::qt::when("placeCloseAction", false, on_place_closed)
        .and_then(|()| crate::qt::trigger("placeCloseAction"));
    if let Err(e) = closing {
        crate::qt::unmet(false);
        stepping(false);
        fail(request, &e);
    }
}

/// A close keeps the engine stepping until the place closes or a dialog waits on the user.
fn stepping(on: bool) {
    static STEPPING: AtomicBool = AtomicBool::new(false);
    if STEPPING.swap(on, Relaxed) != on {
        if on {
            crate::frame::begin();
        } else {
            crate::frame::end();
        }
    }
}

/// A shown dialog waits on the user without the engine stepping.
pub fn dialog_published(state: &str) {
    if serde_json::from_str::<serde_json::Value>(state).is_ok_and(|v| {
        v["VisibleDialogs"]
            .as_array()
            .is_some_and(|d| !d.is_empty())
    }) {
        stepping(false);
    }
}

/// The standalone VM delivers the answer on its next steps; the engine's own handling of it,
/// such as the close it resumes or cancels, runs on the Qt thread.
pub fn dialog_answered(answer: &str) {
    crate::frame::hold(2000);
    if answer.contains("SavePlaceDialog/Save") {
        crate::worker::closing_saves();
    }
    if answer.contains("SavePlaceDialog/Cancel") {
        close_kept();
    }
}

/// The place that was closing stays open.
pub fn close_kept() {
    KEPT.fetch_add(1, Relaxed);
    let _ = crate::qt::on_main(|| {
        crate::qt::unmet(false);
    });
}

fn post_open(path: &str) -> Result<(), String> {
    crate::qt::open_file(path)
}

static CAN_OPEN: AtomicBool = AtomicBool::new(false);
static PENDING_OPEN: Mutex<Option<String>> = Mutex::new(None);
static OPEN_CLOSED: std::sync::Condvar = std::sync::Condvar::new();
/// The open document's file.
static PATH: Mutex<Option<String>> = Mutex::new(None);

pub fn document_path() -> Option<String> {
    PATH.lock().unwrap().clone()
}

/// The open place's number on Roblox, or 0.
pub static PLACE_ID: AtomicU64 = AtomicU64::new(0);

/// Nobody else edits the open place. In Team Create its changes are on Roblox as they are made.
pub static ALONE: AtomicBool = AtomicBool::new(false);

/// Studio's exit asks what becomes of the changes: in a place with a file, and in one without,
/// new or from Roblox. Not in Team Create, which still sends the last of them, nor during an upload.
pub fn asks_to_save() -> bool {
    document_path().is_some()
        || place_open() && ALONE.load(Relaxed) && DIRTY.load(Relaxed) != SAVING
}

/// Studio's title names the open file, also one it opened by itself such as a recovered copy.
pub fn titled(title: &str) {
    let file = title.trim_end_matches(" - Roblox Studio");
    if std::path::Path::new(file).is_absolute() {
        *PATH.lock().unwrap() = Some(file.to_owned());
    }
}

/// Reply on behalf of the document session, with its id and revision.
pub fn reply(request: u64, message: renium_ipc::Message<'_>) {
    send(request, message);
}

// FlagEditor/Src/shouldOpenFromPreinit. Consume the one-shot handoff with
// the first permission reply, even if the answer is no.
static FLAG_EDITOR_PREINIT: AtomicBool = AtomicBool::new(false);

pub fn take_flag_preinit() -> bool {
    FLAG_EDITOR_PREINIT.swap(false, AcqRel)
}

fn flag_preinit(l: L) {
    if emulation::plugin_flag(l, "EnableFlagEditorLuaUI")
        && emulation::plugin_flag(l, "FlagEditorStandaloneLazyLoad")
        && emulation::flag(l, c"GetEngineFeature", "StudioPreinitPayloadHandoff")
    {
        let _ = run(l, |t| {
            let s = S(t);
            let payload = s.method(s.global(c"plugin"), c"GetPreinitPayload", 1, |_| 0);
            if s.kind(payload) == T_TABLE {
                let open = s.field(payload, c"openFlagEditor");
                if s.kind(open) == T_BOOLEAN && unsafe { (api().toboolean)(t, open) } != 0 {
                    FLAG_EDITOR_PREINIT.store(true, Release);
                }
            }
        });
    }
}

unsafe extern "C-unwind" fn fonts_ready(_: L) -> c_int {
    standalone_ready();
    0
}

/// Whether fonts load without a picture.
pub fn loads_fonts() -> bool {
    fonts::load_here()
}

fn standalone_ready() {
    CAN_OPEN.store(true, Release);
    let path = PENDING_OPEN.lock().unwrap().take();
    if let Some(path) = path
        && let Err(e) = post_open(&path)
    {
        fail(OPEN_REQUEST.swap(0, Relaxed), &e);
    }
}

struct Queue {
    pending: AtomicBool,
    jobs: Mutex<VecDeque<(u64, Job)>>,
}

static QUEUES: [Queue; 5] = [const {
    Queue {
        pending: AtomicBool::new(false),
        jobs: Mutex::new(VecDeque::new()),
    }
}; 5];

// A headless command has a caller waiting for its result. If the test starts or ends
// before its next step, the command's own check never gets to answer.
fn discarded(kind: Kind, request: u64, job: Job) {
    if matches!(job, Job::Lua { name: "run", .. }) && crate::headless::no_shell() {
        let what = match kind {
            Kind::Edit => "the place closed",
            _ if crate::worker::leaves() => "the player went to another place",
            _ => "the test started or ended",
        };
        fail(request, &format!("{what} before the code ran"));
    }
}

fn clear_queue(kind: Kind) {
    let queue = &QUEUES[kind as usize];
    let mut jobs = queue.jobs.lock().unwrap();
    let pending = std::mem::take(&mut *jobs);
    queue.pending.store(false, Release);
    drop(jobs);
    for (request, job) in pending {
        discarded(kind, request, job);
    }
}

/// Queue a command for the session of its kind. Drained on that session's next step.
pub fn submit(request: u64, job: Job) {
    submit_to(job.kind(), request, job);
}

/// Queue a command for one side of a Solo test, even while the other is on view.
pub fn submit_beside(side: renium_ipc::PlayRole, request: u64, job: Job) {
    let kind = match side {
        renium_ipc::PlayRole::Server => Kind::PlayServer,
        renium_ipc::PlayRole::Client => Kind::PlayClient,
    };
    submit_to(kind, request, job);
}

fn submit_to(kind: Kind, request: u64, job: Job) {
    if matches!(&job, Job::Drag { op, .. } if !matches!(op, renium_ipc::DragOp::End { .. })) {
        DRAG_ACTIVE.store(true, Release);
    }
    let q = &QUEUES[kind as usize];
    let mut jobs = q.jobs.lock().unwrap();
    if matches!(kind, Kind::Play | Kind::PlayClient | Kind::PlayServer)
        && (!matches!(play_state(), renium_ipc::PlayState::Running(_))
            || matches!(
                &job,
                Job::Collections(_, renium_ipc::CollectionAction::Sample)
            ) && !jobs.is_empty())
    {
        drop(jobs);
        return discarded(kind, request, job);
    }
    jobs.push_back((request, job));
    q.pending.store(true, Release);
    drop(jobs);
    crate::frame::wake();
}

/// Commands of the command bar, and how many clicks on Client/Server the engine has not done yet.
static COMMANDS: Mutex<(usize, Vec<(u64, Job)>)> = Mutex::new((0, Vec::new()));

/// Queue a command of the command bar for the DataModel that is in front once the start, stop or
/// switch of a test asked for before it is done.
pub fn submit_command(request: u64, job: Job) {
    // It could run after its caller was told that it did not.
    if crate::headless::no_shell() && crate::worker::leaves() {
        return discarded(Kind::Play, request, job);
    }
    COMMANDS.lock().unwrap().1.push((request, job));
    submit_commands();
}

/// The engine was asked to show the other side of a test, or has done it.
pub fn switching(begins: bool) {
    let mut commands = COMMANDS.lock().unwrap();
    commands.0 = if begins {
        commands.0 + 1
    } else {
        commands.0 - 1
    };
    drop(commands);
    submit_commands();
}

fn submit_commands() {
    use renium_ipc::{PlayMode, PlayState};
    let mut commands = COMMANDS.lock().unwrap();
    let waits = match play_state() {
        PlayState::Stopped => false,
        // The server is there before the client, which has the view from the start.
        PlayState::Running(_) => {
            commands.0 > 0 || FOCUS.load(Acquire) == 0 && !crate::qt::test_process()
        }
        PlayState::Starting | PlayState::Stopping => true,
    };
    // The place stays in front of a test with a server and clients.
    if !waits || matches!(play_mode(), PlayMode::Server { .. }) {
        for (request, job) in commands.1.drain(..) {
            submit(request, job);
        }
    }
}

/// Runs `work` on Qt's thread once the edits asked for before it are in the place.
pub fn after_edits(work: impl FnOnce() + Send + 'static) -> Result<(), String> {
    if !QUEUES[Kind::Edit as usize].pending.load(Acquire) {
        return crate::qt::on_main(work);
    }
    let work = move || {
        let _ = crate::qt::on_main(work);
    };
    submit(0, Job::After(AfterDrag(Box::new(work))));
    Ok(())
}

/// Work the engine must step for: queued commands or an open in flight.
pub fn busy() -> bool {
    use renium_ipc::{PlayMode::Server, PlayState::*};
    let paused = PLAY_PAUSED.load(Acquire);
    QUEUES.iter().any(|q| q.pending.load(Acquire))
        || SIM_PENDING.load(Acquire) != 0
        || OPEN_REQUEST.load(Relaxed) != 0
        || PENDING.load(Relaxed)
        || DEFERRED.load(Relaxed)
        || log::asked()
        // Beside a server and its players in processes of their own the edited place rests as ever.
        || !(paused || matches!(play_state(), Stopped | Running(Server { .. })))
        || !SERVING.lock().unwrap().is_empty()
        || fitting::first_frame_pending()
        || hot_module::restarting()
        // A test server or client runs its game for as long as it lives.
        || crate::LAUNCH.get().is_some_and(|l| l.role.is_some())
}

/// The open document: its id, revision and the request that opened it.
static DOCUMENT: AtomicU64 = AtomicU64::new(0);
static NEXT_DOCUMENT: AtomicU64 = AtomicU64::new(1);
static REVISION: AtomicU64 = AtomicU64::new(0);
static OPEN_REQUEST: AtomicU64 = AtomicU64::new(0);
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static STANDALONE: AtomicUsize = AtomicUsize::new(0);
static CHILD_DOCUMENT: AtomicBool = AtomicBool::new(false);
/// The test DataModel on view, whose VM serves Play jobs and the command bar: the client
/// once it exists, the server in Run, flipped by the Client/Server toggle. 0 while no test runs.
static FOCUS: AtomicUsize = AtomicUsize::new(0);

/// Whether the view is a test's.
pub fn on_test() -> bool {
    FOCUS.load(Acquire) != 0
}

/// The test DataModel the shell shows, as Studio's panels show the one on view: its VM serves
/// the document's services and the jobs that `follows_view`. `FOCUS`, from that VM's next
/// step. 0 while no test runs.
static SHOWN: AtomicUsize = AtomicUsize::new(0);
/// The edit document's DataModel: the only one whose changes make the place dirty.
static EDIT_VM: AtomicUsize = AtomicUsize::new(0);
/// This process's test DataModels, server then client: Run has a server, Play Solo both.
static PLAY_VMS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
/// The same DataModels, kept after Stop: PlayerRemoving and BindToClose still print then.
static LAST_VMS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

fn edit_vm(l: L) -> bool {
    global_of(l) == EDIT_VM.load(Relaxed)
}

fn server_on_view() -> bool {
    let vm = SHOWN.load(Acquire);
    vm != 0 && vm == PLAY_VMS[0].load(Relaxed)
}

pub(crate) fn server_focused() -> bool {
    let vm = FOCUS.load(Acquire);
    vm != 0 && vm == PLAY_VMS[0].load(Relaxed)
}

/// Whether `l`'s DataModel is the one the shell shows: the shown test DataModel, else the
/// document's.
fn tracked(l: L) -> bool {
    global_of(l)
        == match SHOWN.load(Acquire) {
            0 => EDIT_VM.load(Relaxed),
            shown => shown,
        }
}

/// The role of the test DataModel `l` runs in, in its own process or in Play Solo's; `None` for
/// the edit DataModel.
fn play_role(l: L) -> Option<renium_ipc::PlayRole> {
    let closing = || {
        let slot = |vm: &AtomicUsize| vm.load(Relaxed) == global_of(l);
        LAST_VMS.iter().position(slot).filter(|_| !edit_vm(l))
    };
    play_slot(l)
        .or_else(closing)
        .map(|i| [renium_ipc::PlayRole::Server, renium_ipc::PlayRole::Client][i])
}

fn play_slot(l: L) -> Option<usize> {
    peer_slot().or_else(|| {
        let global = global_of(l);
        PLAY_VMS.iter().position(|vm| vm.load(Relaxed) == global)
    })
}

/// SimulationStep invokes once per click, even between two Heartbeats.
/// Bits 0 and 1 keep idle server/client pumps off the queue lock.
static SIM: Mutex<[VecDeque<Sim>; 2]> = Mutex::new([const { VecDeque::new() }; 2]);
static SIM_PENDING: AtomicU8 = AtomicU8::new(0);
/// SimulationStep.trackRunState follows external changes as well as button presses.
static SIM_PAUSED: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];
static SIM_SHOWN_PAUSED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug)]
pub enum Sim {
    Pause = 1,
    Resume,
    StepForward,
}

/// SimulationStep's `onPause`, `onResume` and `onStepForward` in the test DataModel on view, or
/// in every one as `pauseAll`, `resumeAll` and `stepForwardAll` reach them through
/// `syncRunState`. Its buttons act in Server and Client DataModels only: a test server or
/// client process's own.
pub fn simulate(sim: Sim, all: bool) {
    let focus = FOCUS.load(Acquire);
    let peer = peer_slot();
    let mut queues = SIM.lock().unwrap();
    let mut pending = 0;
    for (i, vm) in PLAY_VMS.iter().enumerate() {
        let vm = vm.load(Relaxed);
        if peer == Some(i) || vm != 0 && (all || vm == focus) {
            queues[i].push_back(sim);
            pending |= 1 << i;
        }
    }
    if pending != 0 {
        SIM_PENDING.fetch_or(pending, Release);
        drop(queues);
        crate::frame::wake();
    }
}

fn pump_simulation(l: L, i: usize) {
    let bit = 1 << i;
    if SIM_PENDING.load(Acquire) & bit == 0 {
        return;
    }
    loop {
        let mut queues = SIM.lock().unwrap();
        let Some(op) = queues[i].pop_front() else {
            let last = SIM_PENDING.fetch_and(!bit, AcqRel) == bit;
            drop(queues);
            if last {
                report_simulation();
            }
            return;
        };
        drop(queues);
        simulation_step(l, i, op);
    }
}

/// A test server or client process's slot in `SIM`: its DataModel is its document.
fn peer_slot() -> Option<usize> {
    let role = crate::LAUNCH.get()?.role?;
    Some(usize::from(role == renium_ipc::PlayRole::Client))
}

/// The SimulationStep action an Actions URI names, and whether it acts in every test DataModel.
pub fn simulation_action(uri: &str) -> Option<(Sim, bool)> {
    let (sim, scope) = match uri.strip_prefix("RunTools/")?.split_once("Physics")? {
        ("Pause", scope) => (Sim::Pause, scope),
        ("Resume", scope) => (Sim::Resume, scope),
        ("StepForward", scope) => (Sim::StepForward, scope),
        _ => return None,
    };
    match scope {
        "All" => Some((sim, true)),
        "Current" => Some((sim, false)),
        _ => None,
    }
}

/// One SimulationStep handler in test DataModel `i`: `RunService:Pause()`, `RunService:Run()`,
/// or `workspace:StepPhysics(1/60)` while not running.
fn simulation_step(l: L, i: usize, op: Sim) {
    let (mut before, mut after) = (String::new(), String::new());
    let r = run(l, |t| {
        let s = S(t);
        let rs = s.service(c"RunService");
        let Some(paused) = simulation_paused(s, rs) else {
            return;
        };
        let state = || s.text(s.field(s.field(rs, c"RunState"), c"Name"));
        before = state().unwrap_or_default();
        match op {
            Sim::Pause | Sim::Resume => {
                let pause = matches!(op, Sim::Pause);
                s.method(rs, if pause { c"Pause" } else { c"Run" }, 0, |_| 0);
                SIM_PAUSED[i].store(pause, Release);
            }
            Sim::StepForward if paused => {
                let ws = s.global(c"workspace");
                s.method(ws, c"StepPhysics", 0, |s| {
                    s.num(1. / 60.);
                    1
                });
            }
            _ => {}
        }
        after = state().unwrap_or_default();
    });
    let (role, op) = (
        ["server", "client"][i],
        ["", "pause", "resume", "step"][op as usize],
    );
    match r {
        Ok(()) => line(format_args!(
            "sim: {role} {op}: RunState {before} -> {after}"
        )),
        Err(e) => line(format_args!("sim: {role} {op} failed: {e}")),
    }
}

fn simulation_paused(s: S, rs: c_int) -> Option<bool> {
    let test = |key| unsafe { (api().toboolean)(s.0, s.method(rs, key, 1, |_| 0)) != 0 };
    (!test(c"IsEdit")).then(|| !test(c"IsRunning"))
}

fn track_run_state(s: S, rs: c_int) {
    if let Some(i) = play_slot(s.0)
        && let Some(paused) = simulation_paused(s, rs)
        && SIM_PAUSED[i].swap(paused, AcqRel) != paused
        && SIM_PENDING.load(Acquire) == 0
    {
        report_simulation();
    }
}

// Edit and its Solo client run in different VMs. The slider can have
// overwritten the exact level by the time the client starts.
static SOLO_LEVEL: AtomicU8 = AtomicU8::new(0);

unsafe extern "C-unwind" fn pass_level(l: L) -> c_int {
    SOLO_LEVEL.store(S(l).number(1) as u8, Relaxed);
    0
}

unsafe extern "C-unwind" fn run_state_changed(l: L) -> c_int {
    let s = S(l);
    track_run_state(s, s.service(c"RunService"));
    0
}

/// The engine steps freely while a test DataModel runs; the shell's Pause and Resume follow the
/// one on view, as SimulationStep's buttons follow the plugin of the DataModel on view.
fn report_simulation() {
    let focus = FOCUS.load(Acquire);
    let shown = if let Some(i) = peer_slot() {
        // A test server or client process shows its own DataModel and runs while it lives.
        SIM_PAUSED[i].load(Acquire)
    } else {
        if focus == 0 {
            return;
        }
        let (mut all, mut shown) = (true, false);
        for (vm, paused) in PLAY_VMS.iter().zip(&SIM_PAUSED) {
            let (vm, paused) = (vm.load(Relaxed), paused.load(Acquire));
            if vm != 0 {
                all &= paused;
                shown |= vm == focus && paused;
            }
        }
        if all {
            // The paused frame draws before the engine parks.
            crate::frame::hold(100);
        }
        if PLAY_PAUSED.load(Acquire) != all {
            set_play_paused(all);
        }
        shown
    };
    if debug_stopped() || SIM_SHOWN_PAUSED.swap(shown, AcqRel) == shown {
        return;
    }
    send(
        0,
        renium_ipc::Message::DebugStateChanged {
            paused: shown,
            script_id: None,
            line: 0,
            stack: renium_ipc::Batch::Borrowed(&[]),
            exception: None,
        },
    );
}

/// Studio's Client/Server toggle: Play Solo's other test DataModel takes the view.
pub fn toggle_focus() {
    let [server, client] = [0, 1].map(|i| PLAY_VMS[i].load(Relaxed));
    if server != 0 && client != 0 {
        let other = if FOCUS.load(Acquire) == client {
            server
        } else {
            client
        };
        FOCUS.store(other, Release);
        if SIM_PAUSED.iter().any(|p| p.load(Acquire)) {
            report_simulation();
        }
        crate::frame::on_focus_changed();
    }
}
/// Property names by class, from ReflectionService, cached for the process.
type PropertyCache = HashMap<String, Names>;
static PROPERTY_NAMES: Mutex<Option<[PropertyCache; 2]>> = Mutex::new(None);

fn send(request: u64, message: renium_ipc::Message<'_>) {
    if request >= ASIDE {
        let why = match message {
            renium_ipc::Message::BackendFault { detail, .. } => Some(detail.to_owned()),
            _ => None,
        };
        ASIDES.lock().unwrap().1.insert(request, why);
        return;
    }
    let frame = renium_ipc::Frame {
        request,
        document: DOCUMENT.load(Relaxed),
        revision: REVISION.load(Relaxed),
        message,
    };
    if let Err(e) = crate::worker::send(&frame) {
        crate::trace::fault(crate::worker::code::PIPE, &e);
    }
}

pub fn fail(request: u64, detail: &str) {
    line(format_args!("luau: request {request} failed: {detail}"));
    send(
        request,
        renium_ipc::Message::BackendFault {
            code: crate::worker::code::REQUEST,
            detail,
        },
    );
}

// ---------------------------------------------------------------------------------------
// Bootstrap.

unsafe fn bootstrap(l: L, global: usize) {
    let mut elevated = false;
    let mut edit = false;
    let mut client = false;
    let mut name = String::new();
    let probe = run(l, |t| {
        let s = S(t);
        // A RobloxScriptSecurity member: reading it fails without the capability.
        let svc = s.service(c"StartPageService");
        s.field(svc, c"openLocalFile");
        elevated = true;
        let game = s.global(c"game");
        name = s.text(s.field(game, c"Name")).unwrap_or_default();
        let rs = s.service(c"RunService");
        let r = s.method(rs, c"IsEdit", 1, |_| 0);
        edit = unsafe { (api().toboolean)(t, r) } != 0;
        let r = s.method(rs, c"IsClient", 1, |_| 0);
        client = unsafe { (api().toboolean)(t, r) } != 0;
    });
    if let Err(e) = probe {
        if !elevated {
            line(format_args!("luau: vm {global:#x} declined: {e}"));
            // The user's plugins have their own Edit VM. It can collect on its own
            // Heartbeat without running any of the document bridge there.
            if collects_edit() && !PLAYING.load(Acquire) {
                let _ = run(l, |t| {
                    let s = S(t);
                    let rs = s.service(c"RunService");
                    let edit = s.method(rs, c"IsEdit", 1, |_| 0);
                    if unsafe { (api().toboolean)(t, edit) } != 0 {
                        PLUGIN_AT.store(PLUGIN_GROWTH_KIB, Relaxed);
                        connect(s, rs, c"Heartbeat", collect_plugins);
                    }
                });
            }
            return;
        }
        line(format_args!("luau: vm {global:#x} probe failed: {e}"));
        return;
    }
    // The standalone DataModel exists from startup; later elevated VMs are documents in edit
    // mode, or the DataModels of a Play or Run session.
    let child = crate::LAUNCH.get().is_some_and(|l| l.role.is_some());
    let kind = if STANDALONE
        .compare_exchange(0, global, AcqRel, Acquire)
        .is_ok()
    {
        Kind::Standalone
    } else if edit || child && !CHILD_DOCUMENT.swap(true, Relaxed) {
        // A test server or client process serves its own DataModel as the document.
        Kind::Edit
    } else {
        Kind::Play
    };
    if kind == Kind::Standalone && login_page::ours(l) {
        STANDALONE.store(0, Release);
        return login_page::stage(l, global);
    }
    line(format_args!(
        "luau: vm {global:#x} {kind:?} game.Name={name:?} IsEdit={edit}"
    ));
    if kind == Kind::Play && LATE.swap(false, AcqRel) {
        return;
    }
    let local_test = kind == Kind::Play && !child;
    if local_test {
        // A short Solo test can end before its client takes its first step. Register
        // it under the same lock as Stop, so it cannot take the next client's slot.
        let play = PLAY.lock().unwrap();
        if client {
            use renium_ipc::{PlayMode, PlayState};
            // A new start can already be waiting for Studio to finish closing
            // the old client. Its server has not started yet either.
            let waiting = play.0 == PlayState::Starting
                && PLAY_VMS[0].load(Relaxed) == 0
                && !crate::worker::start_triggered()
                && !crate::worker::arrives();
            if !matches!(play.1, PlayMode::Solo | PlayMode::Here)
                || (waiting || play.0 == PlayState::Stopped) && !crate::closing::dropped()
            {
                return;
            }
        }
        // A second client is the world of the ad before the game, and ends with it.
        if !client || PLAY_VMS[1].load(Relaxed) == 0 {
            for vms in [&PLAY_VMS, &LAST_VMS] {
                vms[client as usize].store(global, Relaxed);
            }
            if client {
                hold_collector(l);
            } else {
                SERVER_AT.store(GROWTH_KIB, Relaxed);
            }
        }
    }
    if kind == Kind::Edit && player() {
        hold_collector(l);
    }
    let connected = run(l, |t| {
        let s = S(t);
        if local_test || kind == Kind::Edit && crate::launch::test_server() {
            due_threads::begins(s, client && local_test);
        }
        if local_test && !client && play_state() == renium_ipc::PlayState::Stopped {
            let rs = s.service(c"RunService");
            let run = unsafe { (api().toboolean)(t, s.method(rs, c"IsRunMode", 1, |_| 0)) };
            request_play(if run != 0 {
                renium_ipc::PlayMode::Run
            } else {
                renium_ipc::PlayMode::Solo
            });
            line(format_args!("play: started by a plugin, run mode {run}"));
        }
        if kind == Kind::Edit {
            *PROPERTY_NAMES.lock().unwrap() = None;
            EDIT_VM.store(global, Relaxed);
            NEXT_ID.store(1, Relaxed);
            init_ids(s);
            unsafe { (api().pushcclosurek)(t, pump_edit, c"renium".as_ptr(), 0, std::ptr::null()) };
            s.set(REGISTRY, c"renium.defer");
            own_work::reset();
            if edit {
                due_threads::forget();
            }
            forget_document();
            crate::worker::forget_document();
            let game = s.global(c"game");
            // SAFETY: an Instance userdata holds its shared_ptr.
            EDIT_GAME.store(
                unsafe { *((api().topointer)(t, game) as *const usize) },
                Relaxed,
            );
            let service = s.service(c"RunService");
            // SAFETY: as above.
            EDIT_RUN.store(
                unsafe { *((api().topointer)(t, service) as *const usize) },
                Relaxed,
            );
            // From now on the main thread may lock that place, which is no longer the one before.
            crate::beat::opened();
            MARKED.store(true, Relaxed);
        }
        if kind != Kind::Standalone && crate::headless::no_shell() {
            stands::begins(t);
        }
        if kind != Kind::Standalone && (kind == Kind::Play || child) {
            log::follow(t);
            if !crate::headless::no_shell() {
                let selection = s.service(c"Selection");
                connect(s, selection, c"SelectionChanged", collections::on_selection);
            }
        }
        let rs = s.service(c"RunService");
        if kind == Kind::Edit && edit {
            COLLECT_AT.store(GROWTH_KIB, Relaxed);
            connect(s, rs, c"PreRender", pump_edit_render);
        }
        let pump: CFn = match kind {
            Kind::Edit => pump_edit_heartbeat,
            Kind::Standalone => pump_standalone,
            Kind::Play | Kind::PlayClient | Kind::PlayServer => pump_play,
        };
        connect(s, rs, c"Heartbeat", pump);
        if kind == Kind::Edit && child {
            let document = unsafe { (api().newthread)(t) };
            s.set(REGISTRY, c"renium.document");
            let game = s.global(c"game");
            // SAFETY: an Instance userdata holds its shared_ptr.
            DOCUMENT_GAME.store(
                unsafe { *((api().topointer)(t, game) as *const usize) },
                Relaxed,
            );
            DOCUMENT_THREAD.store(document as usize, Release);
            // SAFETY: the engine's data of this thread, which begins as `command` names it.
            RIGHTS.get_or_init(|| unsafe { *(context(l) as *const [usize; 6]) });
            if crate::headless::no_shell() {
                stands::serves();
            }
        }
    });
    if let Err(e) = connected {
        line(format_args!("luau: vm {global:#x} pump not connected: {e}"));
        return;
    }
    // Studio's tools start these services even in an empty place. Without them
    // direct reads like game.TestService fail and WaitForChild can wait forever.
    if kind != Kind::Standalone
        && crate::headless::no_shell()
        && let Err(e) = run(l, |t| {
            let s = S(t);
            for name in [
                c"AnimationFromVideoCreatorService",
                c"EncodingService",
                c"InstanceExtensionsService",
                c"InstanceFileSyncService",
                c"ReflectionService",
                c"RemoteCommandService",
                c"SerializationService",
                c"TestService",
                c"UniqueIdLookupService",
                c"UserService",
                c"VirtualInputManager",
            ] {
                s.service(name);
                s.pop(2);
            }
            if edit {
                s.service(c"GroupService");
                s.service(c"HeightmapImporterService");
                s.service(c"UGCValidationService");
                s.service(c"UIDragDetectorService");
                s.service(c"VisualizationModeService");
                compiled(s, include_str!("quality.luau"));
                let wine = crate::window::wine().is_some();
                s.str(if wine { "wine" } else { "windows" });
                unsafe {
                    (api().pushcclosurek)(t, pass_level, c"renium".as_ptr(), 0, std::ptr::null());
                    (api().pushcclosurek)(t, lua_step, c"renium".as_ptr(), 0, std::ptr::null());
                    (api().call)(t, 3, 2);
                }
                s.set(REGISTRY, c"renium.waitForSlider");
                s.set(REGISTRY, c"renium.restoreQuality");
            } else if client && !child {
                compiled(s, include_str!("play_quality.luau"));
                s.int(SOLO_LEVEL.swap(0, Relaxed).into());
                unsafe { (api().call)(t, 1, 0) };
            } else if kind == Kind::Edit && crate::launch::test_server() {
                compiled(s, include_str!("player_saves.luau"));
                unsafe {
                    (api().pushcclosurek)(
                        t,
                        last_threads::pending,
                        c"renium".as_ptr(),
                        0,
                        std::ptr::null(),
                    );
                    (api().call)(t, 1, 0);
                }
            }
            compiled(s, include_str!("camera_fov.luau"));
            unsafe { (api().call)(t, 0, 0) };
        })
    {
        line(format_args!("luau: vm {global:#x} Studio services: {e}"));
    }
    if kind != Kind::Standalone
        && !edit
        && let Err(e) = run(l, |t| {
            let s = S(t);
            let rs = s.service(c"RunService");
            connect(s, rs, c"PreRender", pump_test_render);
        })
    {
        line(format_args!("luau: vm {global:#x} PreRender: {e}"));
    }
    if kind == Kind::Standalone {
        crate::signin::signed_in();
        if !child {
            flag_preinit(l);
        }
        // Engine dialogs reach the shell for as long as the application runs.
        let loaded = run(l, |t| {
            load_services(S(t), services(), c"renium.lua", true, false)
        });
        if let Err(e) = &loaded {
            line(format_args!("luau: standalone services not loaded: {e}"));
        }
        // Only the window asks for debugger events. Observing them keeps both connections
        // of each finished test alive until this VM collects them.
        if !crate::headless::no_shell()
            && let Err(e) = run(l, |t| {
                load_services(S(t), DEBUGGER, c"renium.debugger", true, false)
            })
        {
            line(format_args!("luau: debugger not loaded: {e}"));
        }
        if !crate::headless::on() || !fonts::load_here() || loaded.is_err() {
            standalone_ready();
        }
    }
    if kind != Kind::Standalone && client && !edit {
        // Pictures show no pointer before the test's first mouse event.
        if crate::headless::on() {
            crate::headless::pointer(false);
            crate::headless::test_comes();
        }
        watch_touches(l);
        if let Err(e) = run(l, |t| {
            compiled(S(t), include_str!("profiles.luau"));
            unsafe { (api().call)(t, 0, 0) };
        }) {
            line(format_args!("luau: player profiles: {e}"));
        }
        emulation::rodux::client(l);
        if !child || !crate::headless::no_shell() {
            hot_module::client(l);
        }
    }
    if kind == Kind::Play {
        // Play Solo's view is its client, from the start; Run has only its server.
        use renium_ipc::PlayMode::{Here, Solo};
        if PLAY_VMS[1].load(Relaxed) == global
            || !client && !matches!(play_mode(), Solo | Here) && FOCUS.load(Acquire) == 0
        {
            FOCUS.store(global, Release);
        }
        if let Err(e) = run(l, |t| {
            load_services(S(t), COMMAND, c"renium.lua", false, true)
        }) {
            line(format_args!("luau: command bar not loaded: {e}"));
        }
        // Only the server starts Solo. Repeating this on its client could undo
        // Stop's render suppression while Studio is destroying both copies.
        if !client || child {
            play_running();
        }
        submit_commands();
        // Its first step ends only when the client has loaded, seconds later. What one picks until
        // then is to be the test's, not the place's.
        if FOCUS.load(Acquire) == global && SHOWN.swap(global, AcqRel) != global {
            show(l);
        }
    }
    if (local_test || kind == Kind::Edit && child)
        && let Err(e) = run(l, |t| {
            let s = S(t);
            let rs = s.service(c"RunService");
            let signal = s.method(rs, c"GetPropertyChangedSignal", 1, |s| {
                s.str("RunState");
                1
            });
            connect_signal(s, signal, run_state_changed);
            track_run_state(s, rs);
            crate::patch::source::loaded();
            crate::frame::test_loaded(client);
            // Don't compete with loading the interface or connecting the players.
            let i = peer_slot().unwrap_or(client as usize);
            PLAY_SAMPLE[i].store(crate::frame::clock() + 5_000, Relaxed);
            PLAY_BYTES[i].store(0, Relaxed);
        })
    {
        line(format_args!("sim: RunState listener failed: {e}"));
    }
    if kind == Kind::Edit {
        if let Err(e) = run(l, |t| {
            load_services(S(t), services(), c"renium.lua", false, false)
        }) {
            line(format_args!("luau: services not loaded: {e}"));
        }
        if !child && crate::headless::no_shell() {
            hot_module::edit(l);
        }
        if !crate::headless::no_shell()
            && let Err(e) = run(l, |t| {
                load_services(S(t), TOUR, c"renium.tour", false, false)
            })
        {
            line(format_args!("luau: tour not loaded: {e}"));
        }
        if OPEN_REQUEST.load(Relaxed) == 0 {
            // Studio opened it by itself, over a place whose instance ids the queue still names.
            clear_queue(Kind::Edit);
        }
        // Document ids stay unique across a return to the Start Page.
        let document = NEXT_DOCUMENT.fetch_add(1, Relaxed);
        DOCUMENT.store(document, Relaxed);
        REVISION.store(0, Relaxed);
        DIRTY.store(CLEAN, Relaxed);
        EDITED.store(false, Relaxed);
        TEAM_MARKS.store(0, Relaxed);
        forget_changes();
        DEFERRED.store(false, Release);
        *HISTORY.lock().unwrap() = None;
        *STEPS.lock().unwrap() = Default::default();
        crate::spare::forget_snapshot();
        REPLIES.lock().unwrap().clear();
        FIRST_RECORDING.store(true, Relaxed);
        crate::worker::opened();
        QUEUES[Kind::Edit as usize]
            .jobs
            .lock()
            .unwrap()
            .retain(|(_, j)| !matches!(j, Job::Drag { .. }));
        PENDING.store(true, Relaxed);
        let (mut root, mut name) = (0, String::new());
        let r = run(l, |t| {
            let s = S(t);
            let game = s.global(c"game");
            // Loading services creates descendants before their _saved handler exists.
            watch_changes(s, game, !child);
            // Studio can finish a lighting conversion or add missing services before
            // the first step. Headless should see its mark just as it would a step later. In
            // Team Create Roblox never gets what each editor adds that way.
            if let Some(mark) = mark() {
                let headless = crate::headless::no_shell();
                if headless {
                    ALONE.store(!in_team(s), Relaxed);
                }
                if !headless || !ALONE.load(Relaxed) {
                    mark.store(false, Relaxed);
                }
                MARKED.store(false, Relaxed);
                if crate::headless::restored() {
                    mark.store(true, Relaxed);
                    DIRTY.store(CHANGED, Relaxed);
                }
            }
            FIRST_CAMERA.store(current_camera(s), Relaxed);
            SERVICE_COUNT.store(service_count(s), Relaxed);
            // Roblox's lighting notice and plugins pick something before this.
            let picked = s.method(s.service(c"Selection"), c"Get", 1, |_| 0);
            if unsafe { (api().objlen)(t, picked) } > 0 {
                record(|d| d.selection = true);
            }
            root = id_of(s, game);
            name = s.text(s.field(game, c"Name")).unwrap_or_default();
        });
        match r {
            Ok(()) => {
                line(format_args!(
                    "luau: document {document} opened, root {root}"
                ));
                crate::frame::session_ready();
                if crate::launch::test_server() {
                    crate::launch::place_open();
                }
                send(
                    OPEN_REQUEST.swap(0, Relaxed),
                    renium_ipc::Message::DocumentOpened { root },
                );
                // DocumentOpened names only the root; its record carries the DataModel's Name,
                // which a service's Parent shows.
                let item = renium_ipc::Instance {
                    id: root,
                    parent: 0,
                    index: 0,
                    class: "DataModel",
                    name: &name,
                    has_children: true,
                };
                send(
                    0,
                    renium_ipc::Message::InstancesAdded(renium_ipc::Batch::Borrowed(&[item])),
                );
                // The frontend's Output starts empty at DocumentOpened, after local plugins ran.
                if !child && let Err(e) = run(l, log::follow) {
                    line(format_args!("luau: output not followed: {e}"));
                }
                if edit && !child {
                    tutorial_links::bind(l);
                    crate::input_config::bindings();
                }
                for name in ["watchPlace", "state"] {
                    if name == "watchPlace" && crate::headless::no_shell() {
                        continue;
                    }
                    submit(
                        0,
                        Job::Lua {
                            name,
                            args: "{}".into(),
                            raw: Raw(Vec::new()),
                        },
                    );
                }
            }
            Err(e) => fail(OPEN_REQUEST.swap(0, Relaxed), &e),
        }
    }
}

/// Studio's lock for a thread that works on a DataModel it does not step. See `hold` in
/// renium-prep.
struct Hold {
    lock: Lock,
    unlock: Unlock,
    instance: usize,
}
static HOLD: OnceLock<Hold> = OnceLock::new();
type Lock = unsafe extern "C-unwind" fn(*mut [usize; 16], usize, u32);
type Unlock = unsafe extern "C-unwind" fn(*mut [usize; 16]);

/// A test process's own document as an Instance, a Luau thread of it, and whether its scripts
/// stand at a breakpoint.
static DOCUMENT_GAME: AtomicUsize = AtomicUsize::new(0);
static DOCUMENT_THREAD: AtomicUsize = AtomicUsize::new(0);
static STANDS: AtomicBool = AtomicBool::new(false);
/// What the document's own step may do, which the main thread takes over with its work.
static RIGHTS: OnceLock<[usize; 6]> = OnceLock::new();

/// `stands(on)`: a test process's scripts stop, or go on right after this call. Answers whether
/// this is one.
unsafe extern "C-unwind" fn lua_stands(l: L) -> c_int {
    let child = DOCUMENT_THREAD.load(Acquire) != 0 && HOLD.get().is_some();
    let on = unsafe { (api().toboolean)(l, 1) } != 0;
    STANDS.store(child && on, Release);
    unsafe { (api().pushboolean)(l, child.into()) };
    1
}

unsafe extern "C-unwind" fn pump_standalone(l: L) -> c_int {
    if !CAN_OPEN.load(Acquire) {
        fonts::load(l);
    }
    // At a breakpoint the whole DataModel of a test process stands still, and with it the step
    // that serves the shell. The main thread does it then, as for Studio's own windows. A place that
    // stands before its first step still loads.
    static ASKED: AtomicBool = AtomicBool::new(false);
    let waits = PENDING.load(Relaxed) || QUEUES[Kind::Edit as usize].pending.load(Acquire);
    let serves = waits && STANDS.load(Acquire) && RIGHTS.get().is_some();
    if serves && !ASKED.swap(true, AcqRel) {
        let _ = crate::qt::on_main(|| {
            ASKED.store(false, Release);
            serve_standing();
        });
    }
    drain(l, Kind::Standalone);
    0
}

fn serve_standing() {
    // The test can close first, or go on. Then this is work of its own steps, or of nobody.
    // SAFETY: the document of this process, which has to ask for the debugger's stop in it.
    let _ = unsafe {
        locked_still(DOCUMENT_GAME.load(Relaxed) - instance(), || {
            if STANDS.load(Acquire)
                && let Some(&rights) = RIGHTS.get()
            {
                let document = DOCUMENT_THREAD.load(Acquire) as L;
                let now = context(document) as *mut [usize; 7];
                // This thread's own rights, which `context` found; they come back below. It also notes
                // there what Luau runs here and how to ask that for its rights, which nothing may find
                // once it is gone.
                let before = now.cast::<[usize; 6]>().replace(rights);
                context(document);
                flush(document);
                drain(document, Kind::Edit);
                *now.cast() = before;
                ((*now)[3], (*now)[6]) = (0, 0);
            }
        })
    };
}

/// The DataModel of the open place.
pub(crate) fn open_place() -> usize {
    EDIT_GAME.load(Relaxed).wrapping_sub(instance())
}

/// The `RunService` of the open place, or 0 while none is open.
pub(crate) fn open_run() -> usize {
    match DOCUMENT.load(Relaxed) == 0 || crate::beat::closing() {
        true => 0,
        false => EDIT_RUN.load(Relaxed),
    }
}

/// Do `work` while no other thread changes the open place, if there is one. Not once that closes. Main
/// thread.
pub(crate) fn undisturbed(work: impl FnOnce()) {
    if DOCUMENT.load(Relaxed) == 0 {
        work();
    } else if EDIT_GAME.load(Relaxed) != 0 && !crate::beat::closing() {
        // SAFETY: this thread is told of its close before it goes.
        let _ = unsafe { locked(open_place(), work) };
    }
}

/// How far into a DataModel its Instance lies.
pub(crate) fn instance() -> usize {
    HOLD.get().map_or(0, |h| h.instance)
}

/// [`locked`] for a place that can begin to close before this has its turn. Main thread.
///
/// # Safety
/// The same until [`stands::gone`] hears of it.
pub(crate) unsafe fn locked_still(model: usize, work: impl FnOnce()) -> Result<(), String> {
    let mut done = Err("the place closes".into());
    // SAFETY: the caller's word.
    crate::closing::opens(model, || done = unsafe { locked(model, work) });
    done
}

/// Do `work` while no step of `data_model` runs. Studio refuses one that has closed.
///
/// # Safety
/// `data_model` is a live DataModel this thread does not step.
pub(crate) unsafe fn locked(data_model: usize, work: impl FnOnce()) -> Result<(), String> {
    let hold = (HOLD.get()).ok_or("this bundle has no rule for the lock of a DataModel")?;
    let mut held = [0; 16];
    unsafe {
        crate::task::told(|| (hold.lock)(&mut held, data_model, 1))?;
        // Also where an exception of Studio's ends the work: nothing would step it ever again.
        let _end = Defer(|| (hold.unlock)(&mut held));
        work();
    }
    Ok(())
}

fn tell_scripts(l: L) {
    if log::asked()
        && let Err(e) = run(l, log::tell)
    {
        line(format_args!(
            "luau: the scripts of Output have no names: {e}"
        ));
    }
}

unsafe extern "C-unwind" fn pump_play(l: L) -> c_int {
    tell_scripts(l);
    fonts::load(l);
    images::load(l);
    let global = global_of(l);
    last_threads::stepped(global);
    if let Some(i) = PLAY_VMS.iter().position(|vm| vm.load(Relaxed) == global) {
        watch_play_heap(i, [&SERVER_AT, &CLIENT_AT][i]);
        if i == 1 {
            release_collector(l, &CLIENT_AT);
            collect_steps(l, &CLIENT_AT, CLIENT_GROWTH_KIB);
            crate::frame::client_steps();
        } else if SERVER_AT.load(Relaxed) <= 1 {
            collect_steps(l, &SERVER_AT, GROWTH_KIB);
        }
        due_threads::step(l, i);
        pump_simulation(l, i);
        drain(l, [Kind::PlayServer, Kind::PlayClient][i]);
    }
    if global == FOCUS.load(Acquire) {
        if SHOWN.swap(global, AcqRel) != global && !show(l) {
            return 0;
        }
        flush(l);
        drain(l, Kind::Play);
    }
    0
}

/// The shell shows this test DataModel, as Studio's panels show the one on view. Once per
/// DataModel, as Studio runs its plugins in each: its id tables, change signals and the
/// document's services, the command bar keeping its own `run`. Then the root and this
/// DataModel's selection replace the last one's pending changes. False when the test ended
/// before its tree was ready: the shell shows the document again.
fn show(l: L) -> bool {
    let started = std::time::Instant::now();
    let (mut loaded, mut root) = (false, 0);
    let r = run(l, |t| {
        let s = S(t);
        let game = s.global(c"game");
        if s.kind(s.field(REGISTRY, c"renium.objs")) != T_TABLE {
            init_ids(s);
            watch_changes(s, game, false);
            let command = s.field(REGISTRY, c"renium.lua");
            load_services(s, services(), c"renium.lua", false, true);
            let services = s.field(REGISTRY, c"renium.lua");
            s.field(command, c"run");
            s.set(services, c"run");
            loaded = true;
        } else {
            // PlayFocus gives the shell a fresh tree even when returning to a previous VM.
            for name in [c"renium.ann", c"renium.open", c"renium.added"] {
                unsafe { (api().createtable)(t, 0, 0) };
                s.set(REGISTRY, name);
            }
            unsafe { (api().pushnil)(t) };
            s.set(REGISTRY, c"renium.searchRoots");
        }
        root = id_of(s, game);
    });
    let (vm, role) = (global_of(l), play_role(l));
    match r {
        Ok(()) if loaded => line(format_args!(
            "luau: vm {vm:#x} {role:?} services in {} ms",
            started.elapsed().as_millis()
        )),
        Ok(()) => {}
        Err(e) => {
            line(format_args!("luau: vm {vm:#x} not shown: {e}"));
            return true;
        }
    }
    let play = PLAY.lock().unwrap();
    if play.0 == renium_ipc::PlayState::Stopped {
        return false;
    }
    line(format_args!("luau: vm {vm:#x} {role:?} shown, root {root}"));
    forget_changes();
    send(0, renium_ipc::Message::PlayFocus { root, role });
    drop(play);
    if crate::headless::no_shell() {
        widget_titles_changed();
        return true;
    }
    // The Explorer waits for nothing: asked for, the page would come a slow first step later.
    execute(
        l,
        0,
        Job::Children {
            parent: root,
            cursor: 0,
        },
    );
    widget_titles_changed();
    if role == Some(renium_ipc::PlayRole::Server) {
        execute(l, 0, Job::QueryCamera);
    }
    record(|d| d.selection = true);
    true
}

/// The DataModel the shell shows changed: the pending changes carry the last one's ids.
fn forget_changes() {
    drag_selection::reset();
    DRAG_ACTIVE.store(false, Relaxed);
    DISCARD.store(false, Relaxed);
    *INSPECTED.lock().unwrap() = Default::default();
    *DELTAS.lock().unwrap() = Deltas::default();
    ADDED.store(false, Relaxed);
    *PAGE_CACHE.lock().unwrap() = (0, 0);
}

/// `debuggable(on)`: compile scripts without optimization. At level 2 a small function has no frame
/// of its own: no call to step over, no caller, no arguments, and a breakpoint in it stops for its
/// first caller only.
unsafe extern "C-unwind" fn lua_debuggable(l: L) -> c_int {
    static OURS: AtomicBool = AtomicBool::new(false);
    if let Some(flag) = PLAIN_BYTECODE.get() {
        if unsafe { (api().toboolean)(l, 1) } != 0 {
            OURS.fetch_or(!flag.swap(true, Relaxed), Relaxed);
        } else if OURS.swap(false, Relaxed) {
            flag.store(false, Relaxed);
        }
    }
    0
}

/// `post(name, json)`: a request from one DataModel's services to another's: the debugger's
/// stops to the document, the document's Run to Cursor to the debugger.
unsafe extern "C-unwind" fn lua_post(l: L) -> c_int {
    let s = S(l);
    let name = match s.text(1).as_deref() {
        Some("debugStopped") => "debugStopped",
        Some("breakpointInfo") => "breakpointInfo",
        Some("step") => "step",
        Some("testScript") => "testScript",
        Some("placeScript") => "placeScript",
        _ => return 0,
    };
    let args = s.text(2).unwrap_or_default();
    let request = s.number(3) as u64;
    if name == "testScript" && !matches!(play_state(), renium_ipc::PlayState::Running(_)) {
        fail(request, &format!("unknown script {args}"));
        return 0;
    }
    submit(
        request,
        Job::Lua {
            name,
            args,
            raw: Raw(Vec::new()),
        },
    );
    0
}

/// `trace(text)`: a `luau:` line in the bridge trace, when one is open.
unsafe extern "C-unwind" fn lua_trace(l: L) -> c_int {
    if crate::trace::enabled() {
        line(format_args!("luau: {}", S(l).text(1).unwrap_or_default()));
    }
    0
}

/// `posed(on)`: [`crate::qt::posed`].
unsafe extern "C-unwind" fn lua_posed(l: L) -> c_int {
    unsafe { (api().pushboolean)(l, crate::qt::posed((api().toboolean)(l, 1) != 0).into()) };
    1
}

/// `globals()`: the services' global table. `getfenv` would return it too, but would take
/// the services' fast global access away.
unsafe extern "C-unwind" fn lua_globals(l: L) -> c_int {
    unsafe { (api().pushvalue)(l, GLOBALS) };
    1
}

static DEFERRED: AtomicBool = AtomicBool::new(false);

fn schedule_flush(l: L) -> bool {
    if play_state() != renium_ipc::PlayState::Stopped {
        return false;
    }
    if DEFERRED.swap(true, AcqRel) {
        return true;
    }
    let a = api();
    unsafe {
        let top = (a.gettop)(l);
        (a.getfield)(l, GLOBALS, c"task".as_ptr());
        if (a.type_)(l, -1) == T_TABLE {
            (a.getfield)(l, -1, c"defer".as_ptr());
            (a.getfield)(l, REGISTRY, c"renium.defer".as_ptr());
            if (a.type_)(l, -2) == T_FUNCTION && (a.type_)(l, -1) == T_FUNCTION {
                (a.call)(l, 1, 0);
                (a.settop)(l, top);
                return true;
            }
        }
        (a.settop)(l, top);
    }
    DEFERRED.store(false, Release);
    false
}

unsafe extern "C-unwind" fn pump_edit(l: L) -> c_int {
    step_edit(l, None);
    0
}

unsafe extern "C-unwind" fn pump_edit_render(l: L) -> c_int {
    crate::frame::input_handled();
    step_edit(l, Some(false));
    0
}

/// A test's panels hear keys as the place's do, when it is on view.
unsafe extern "C-unwind" fn pump_test_render(l: L) -> c_int {
    if [0, global_of(l)].contains(&SHOWN.load(Acquire)) {
        crate::frame::input_handled();
    }
    0
}

/// `signal`: after the listeners of `PreRender`, or of `Heartbeat` (true).
fn step_edit(l: L, signal: Option<bool>) {
    if !edit_vm(l) {
        return;
    }
    DEFERRED.store(false, Release);
    let armed = own_work::disarm();
    let revision = REVISION.load(Relaxed);
    let peer = peer_slot();
    if let Some(i) = peer {
        pump_simulation(l, i);
    }
    if let Some(mark) = mark() {
        let mut marked = mark.load(Relaxed);
        let marks = TEAM_MARKS.swap(0, Relaxed);
        if marked != MARKED.load(Relaxed) && own_mark(l, marks) && marked && !dirty() {
            mark.store(false, Relaxed);
            marked = false;
            if marks != 0 {
                send(0, renium_ipc::Message::TeamMark(false));
            }
        } else if marks != 0 {
            edited();
        }
        if !MARKED.swap(marked, Relaxed) && marked {
            // No script hears of a change to tags or terrain.
            if DIRTY.load(Relaxed) == CLEAN {
                line(format_args!("luau: dirty: Studio says so"));
                DIRTY.store(CHANGED, Relaxed);
                PENDING.store(true, Relaxed);
            }
            // Studio only recovers a place with this mark. Plugins may report changes
            // while loading, before the editor itself has any changes to save.
            crate::plugins::early_recovery(false);
        }
    }
    EDITED.store(false, Relaxed);
    // A shown test DataModel's own step flushes the changes the shell sees.
    if SHOWN.load(Acquire) == 0 {
        flush(l);
    }
    drain(l, Kind::Edit);
    if let Some(heartbeat) = signal {
        crate::spare::tidy_history();
        own_work::look(l, heartbeat);
        if heartbeat && let Some(i) = peer {
            watch_play_heap(i, &COLLECT_AT);
        }
        if heartbeat && player() {
            release_collector(l, &COLLECT_AT);
            collect_edit(l, &COLLECT_AT, CLIENT_GROWTH_KIB);
        } else if heartbeat {
            // Once Edit has loaded, commands leave much smaller batches of garbage.
            collect_edit(l, &COLLECT_AT, 1024);
        }
    } else if armed {
        // SAFETY: the live Edit state.
        unsafe { own_work::arm(l) };
    }
    if own_work::DREW.swap(false, Relaxed) {
        SCENE.store(true, Relaxed);
        crate::frame::widgets_changed();
    }
    // The shell asks for a picture after a change it hears of, and hears only of what it shows.
    if crate::frame::working() && SCENE.swap(false, Relaxed) && REVISION.load(Relaxed) == revision {
        send(0, renium_ipc::Message::SceneChanged);
    }
}

const GROWTH_KIB: usize = 8 * 1024;
const CLIENT_GROWTH_KIB: usize = 2 * GROWTH_KIB;
const PLUGIN_GROWTH_KIB: usize = 512;
const LUA_GCSTOP: c_int = 0;
const LUA_GCRESTART: c_int = 1;
const LUA_GCCOLLECT: c_int = 2;
const LUA_GCCOUNT: c_int = 3;
const LUA_GCSTEP: c_int = 6;
static COLLECT_AT: AtomicUsize = AtomicUsize::new(GROWTH_KIB);
static SERVER_AT: AtomicUsize = AtomicUsize::new(GROWTH_KIB);
static PLUGIN_AT: AtomicUsize = AtomicUsize::new(PLUGIN_GROWTH_KIB);
static PANEL_INPUT: AtomicBool = AtomicBool::new(false);

// Solo runs two VMs in one process. Each must collect its own copies.
static PLAY_SAMPLE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static PLAY_BYTES: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// A small Luau heap can hold a large batch of native objects. Collect once even if
/// the first script already dropped its copies by the time we take the first sample.
fn watch_play_heap(i: usize, at: &AtomicUsize) {
    static TRIM: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];
    let now = crate::frame::clock();
    if now < PLAY_SAMPLE[i].load(Relaxed) || !collects_edit() {
        return;
    }
    PLAY_SAMPLE[i].store(now + 500, Relaxed);
    if crate::frame::test_settling() || at.load(Relaxed) == usize::MAX {
        return;
    }
    let bytes = crate::frame::private_bytes();
    if bytes.saturating_sub(PLAY_BYTES[i].fetch_min(bytes, Relaxed)) >= 16 << 20 {
        PLAY_BYTES[i].store(bytes, Relaxed);
        // Run has one copy. In Solo let the client finish loading the server's scripts first.
        if peer_slot().is_none() && (i == 1 || play_mode() == renium_ipc::PlayMode::Run) {
            bytecode::trim();
        }
        at.store(1, Relaxed);
        TRIM[i].store(true, Relaxed);
    } else if at.load(Relaxed) > 1 && TRIM[i].swap(false, Relaxed) {
        // The copies are gone, but workers can still hold their empty pages.
        crate::plugins::bump_collect();
    }
}

unsafe extern "C-unwind" fn collect_plugins(l: L) -> c_int {
    // Live sync leaves smaller batches behind between commands.
    collect_edit(l, &PLUGIN_AT, PLUGIN_GROWTH_KIB);
    0
}

/// Tools such as Pivot load many modules at once. Edit can then sleep before the
/// collector reaches their temporary objects. Finish the current cycle and one
/// that starts after the load, in small steps on the document's own thread.
fn collect_edit(l: L, at: &AtomicUsize, growth: usize) {
    if collects_edit() {
        collect_steps(l, at, growth);
    }
}

fn collect_steps(l: L, at: &AtomicUsize, growth: usize) {
    let Some(&gc) = GC.get() else { return };
    // SAFETY: this is a live VM inside its Heartbeat callback.
    let kib = || unsafe { gc(l, LUA_GCCOUNT, 0) as usize };
    let threshold = at.load(Relaxed);
    // Recording commands leave temporary tables and coroutine stacks on the client.
    // While the renderer gives back its pages, collect batches as small as 2 MiB.
    let due = if growth == CLIENT_GROWTH_KIB && crate::frame::picture_cleanup_pending() {
        threshold.saturating_sub(CLIENT_GROWTH_KIB - 2 * 1024)
    } else {
        threshold
    };
    if kib() < due || unsafe { gc(l, LUA_GCSTEP, 256) } == 0 {
        return;
    }
    if threshold == 0 {
        at.store(kib() + growth, Relaxed);
        crate::frame::trim_when_quiet();
    } else {
        at.store(0, Relaxed); // run the second cycle even if the first freed enough
    }
}

fn collects_edit() -> bool {
    GC.get().is_some() && crate::headless::no_shell() && crate::speed::Speed::EditGc.on()
}

/// The VM of a client that loads Roblox's interface: 10,600 modules in its first step. The
/// collector went through them again and again as the VM grew, a sixth of that step. Now it goes
/// through them each time the load has added `LOAD_KIB`, and once at the second heartbeat, when over
/// half of what the load made has become garbage. Without that last pass its pages stay half full.
/// At the first heartbeat 26 MiB of it are often still held.
static LOADING: AtomicUsize = AtomicUsize::new(0);
static LOAD_AT: AtomicUsize = AtomicUsize::new(0);
const LOAD_KIB: usize = 48 * 1024;
/// The interface goes on making garbage, and the engine's collector waits until the heap has grown by
/// a quarter. The game's scripts have a VM of their own.
static CLIENT_AT: AtomicUsize = AtomicUsize::new(usize::MAX);

/// A separate player's game is its process's document.
pub(crate) fn player() -> bool {
    (crate::LAUNCH.get()).is_some_and(|l| l.role == Some(renium_ipc::PlayRole::Client))
}

pub(crate) fn loading_client() -> bool {
    LOADING.load(Relaxed) != 0
}

fn hold_collector(l: L) {
    if let Some(&gc) = GC.get()
        && crate::speed::Speed::ClientGc.on()
    {
        LOADING.store(global_of(l), Relaxed);
        // A separate player loads enough interface modules to cross 48 MiB twice
        // before its first heartbeat. One pass at 72 MiB costs less than those two.
        let first = if player() && crate::headless::no_shell() {
            72 * 1024
        } else {
            LOAD_KIB
        };
        LOAD_AT.store(first, Relaxed);
        CLIENT_AT.store(usize::MAX, Relaxed);
        // SAFETY: on the thread that runs this VM.
        unsafe { gc(l, LUA_GCSTOP, 0) };
    }
}

fn collect_load(l: L) {
    if LOADING.load(Relaxed) != global_of(l) {
        return;
    }
    let gc = GC.get().unwrap();
    // SAFETY: on the thread that runs this VM, inside its require call.
    unsafe {
        if gc(l, LUA_GCCOUNT, 0) as usize >= LOAD_AT.load(Relaxed) {
            gc(l, LUA_GCCOLLECT, 0);
            gc(l, LUA_GCSTOP, 0);
            LOAD_AT.store(gc(l, LUA_GCCOUNT, 0) as usize + LOAD_KIB, Relaxed);
        }
    }
}

fn release_collector(l: L, at: &AtomicUsize) {
    if LOADING.load(Relaxed) != global_of(l) || LOAD_AT.swap(usize::MAX, Relaxed) != usize::MAX {
        return;
    }
    LOADING.store(0, Relaxed);
    crate::patch::tree::remember();
    let gc = GC.get().unwrap();
    // SAFETY: on the thread that runs this VM.
    let (had, kib) = unsafe {
        let had = gc(l, LUA_GCCOUNT, 0);
        gc(l, LUA_GCRESTART, 0);
        gc(l, LUA_GCCOLLECT, 0);
        (had, gc(l, LUA_GCCOUNT, 0))
    };
    if crate::speed::Speed::InterfaceGc.on() {
        at.store(kib as usize + CLIENT_GROWTH_KIB, Relaxed);
    }
    crate::frame::trim_when_quiet();
    line(format_args!(
        "luau: the client has {kib} KiB after its load, {had} before"
    ));
}

unsafe extern "C-unwind" fn pump_edit_heartbeat(l: L) -> c_int {
    // A separate server runs its game in the document VM.
    if crate::launch::test_server() {
        due_threads::step(l, 0);
    }
    tell_scripts(l);
    fonts::load(l);
    images::load(l);
    if crate::frame::PLUGINS.load(Acquire) || MOUSE_OWNER.load(Relaxed) != 0 {
        plugin_mouse(None);
    }
    step_edit(l, Some(true));
    0
}

fn capture_plugin_mouse(l: L) {
    let Some(&[manager_off, dm_off, ..]) = PLUGIN_MOUSE.get() else {
        return;
    };
    // Studio puts plugin in the script's globals. A separate player's interface can make
    // 60,000 require calls without one. Avoid a new Luau thread for each of those calls.
    let s = S(l);
    s.str("plugin");
    unsafe { (api().rawget)(l, GLOBALS) };
    let present = s.kind(-1) == T_USERDATA;
    s.pop(1);
    if !present {
        return;
    }
    let _ = run(l, |t| {
        let s = S(t);
        let plugin = s.global(c"plugin");
        if s.kind(plugin) == T_USERDATA
            && s.text(s.field(plugin, c"ClassName")).as_deref() == Some("Plugin")
        {
            // SAFETY: verified RBX::Plugin userdata on the live Edit VM thread.
            let p = unsafe { *((api().topointer)(t, plugin) as *const usize) };
            if p != 0 {
                let m = unsafe { *((p + manager_off) as *const usize) };
                let dm = unsafe { *((p + dm_off) as *const usize) };
                if m != 0 && dm != 0 {
                    PLUGIN_MANAGER.store(m, Release);
                    EDIT_DM.store(dm, Release);
                }
            }
        }
    });
}

// GetSelectedRibbonTool can be None before any plugin activates, and Select
// even while a plugin owns the mouse. Read what IsActivatedWithExclusiveMouse
// tests on Edit's own step. Only the identity, never a borrow, crosses steps.
fn plugin_mouse(release: Option<&str>) {
    let Some(&[_, _, lookup, flag, deactivate, name]) = PLUGIN_MOUSE.get() else {
        return;
    };
    let mut owner = 0;
    let (manager, dm) = (PLUGIN_MANAGER.load(Acquire), EDIT_DM.load(Acquire));
    if manager != 0 && dm != 0 && crate::frame::PLUGINS.load(Acquire) && !PLAY_RUNNING.load(Acquire)
    {
        // SAFETY: live PluginManager singleton and Edit's DataModel pointer under DM lock.
        unsafe {
            let active: unsafe extern "C-unwind" fn(usize, usize) -> usize =
                std::mem::transmute(lookup);
            let p = active(manager, dm);
            if p != 0 && *((p + flag) as *const u8) != 0 {
                owner = p;
            }
        }
    }
    if release.is_none() && MOUSE_OWNER.load(Relaxed) == owner {
        return;
    }
    let id = (owner != 0)
        .then(|| {
            // SAFETY: the live Plugin's Instance.Name points at an MSVC string.
            unsafe { crate::beta_features::string(*((owner + name) as *const usize)) }
        })
        .filter(|n| n.starts_with("user_") || n.starts_with("cloud_"));
    if let Some(expected) = release {
        if id.as_deref() == Some(expected) {
            // SAFETY: the reflected Plugin.Deactivate method, on its own DM.
            let stop: unsafe extern "C-unwind" fn(usize) =
                unsafe { std::mem::transmute(deactivate) };
            unsafe { stop(owner) };
            MOUSE_OWNER.store(0, Relaxed);
        }
        return;
    }
    MOUSE_OWNER.store(owner, Relaxed);
    if crate::trace::enabled() {
        line(format_args!("luau: plugin_mouse {id:?}"));
    }
    send(0, renium_ipc::Message::PluginMouse(id.as_deref()));
}

/// The Explorer's id tables, anchored in this VM's registry: id -> instance, instance -> id, and
/// what the shell was told about each.
fn init_ids(s: S) {
    for table in [
        c"renium.objs",
        c"renium.ids",
        c"renium.ann",
        c"renium.open",
        c"renium.added",
        c"renium.watched",
        c"renium.playing",
    ] {
        unsafe { (api().createtable)(s.0, 0, 0) };
        s.set(REGISTRY, table);
    }
}

fn watch_changes(s: S, game: c_int, edit: bool) {
    // Only the window follows the game's tree. Edit still needs its save and sound signals.
    if !edit && crate::headless::no_shell() {
        return;
    }
    let selection = s.service(c"Selection");
    for (owner, signal, callback) in [
        (game, c"ItemChanged", on_changed as CFn),
        (game, c"DescendantAdded", on_added),
        (game, c"DescendantRemoving", on_removing),
        (selection, c"SelectionChanged", on_selection),
    ] {
        connect(s, owner, signal, callback);
    }
}

/// `owner.signal:Connect(callback)`.
fn connect(s: S, owner: c_int, signal: &CStr, callback: CFn) {
    connect_signal(s, s.field(owner, signal), callback);
}

/// Leaves the connection on the stack so callers can retain it for Disconnect.
fn connect_signal(s: S, sig: c_int, callback: CFn) {
    // SAFETY: the thread that runs here.
    unsafe { leave_script(s.0) };
    s.method(sig, c"Connect", 1, |s| {
        unsafe { (api().pushcclosurek)(s.0, callback, c"renium".as_ptr(), 0, std::ptr::null()) };
        1
    });
}

fn drain(l: L, kind: Kind) {
    drain_with(kind, |req, job| execute(l, req, job), || schedule_flush(l));
}

fn drain_with(
    kind: Kind,
    mut run_job: impl FnMut(u64, Job),
    mut defer_flush: impl FnMut() -> bool,
) {
    let q = &QUEUES[kind as usize];
    if !q.pending.load(Acquire) {
        return;
    }
    loop {
        let next = {
            let mut jobs = q.jobs.lock().unwrap();
            let mut next = jobs.pop_front();
            if matches!(next, Some((_, Job::Drag { op, .. })) if op.coalescible()) {
                while matches!(jobs.front(), Some((_, Job::Drag { op, .. })) if op.coalescible()) {
                    next = jobs.pop_front();
                }
            }
            // Not while the last one still runs: a save asked for meanwhile has to come after it.
            if next.is_none() {
                q.pending.store(false, Release);
            }
            next
        };
        let Some((request, job)) = next else { return };
        let defer = match job {
            // In headless Edit the reply still needs the changes from this command. With
            // direct logging its output has already arrived, so flush before the next frame.
            Job::Lua { name: "run", .. } => crate::headless::no_shell() && log::immediate(),
            Job::Lua { .. } | Job::PickMaterial(_) => false,
            _ => true,
        };
        let began = std::time::Instant::now();
        run_job(request, job);
        // Once a script ran too long the engine ends every other one of the same step.
        if PENDING.load(Relaxed) || began.elapsed().as_secs() > 0 {
            if !defer || kind != Kind::Edit || !defer_flush() {
                q.pending.store(true, Release);
            }
            return;
        }
    }
}

// ---------------------------------------------------------------------------------------
// Luau services, output and play state.

include!("scripts.rs");

fn services() -> &'static str {
    if crate::headless::no_shell() {
        HEADLESS_SERVICES
    } else {
        SERVICES
    }
}

/// Compile and run a service chunk with the `api` table; its returned handlers serve jobs as
/// `key`. The standalone session also relays engine dialogs.
/// Run a services chunk with its `api` table and keep what it returns under `key`. `test`:
/// a test DataModel, which leaves bindings to the application and the place to the document.
fn load_services(s: S, source: &str, key: &CStr, standalone: bool, test: bool) {
    let t = s.0;
    let a = api();
    // SAFETY: the thread that runs here.
    unsafe { leave_script(t) };
    compiled(s, source);
    let chunk = s.top();
    unsafe { (a.createtable)(t, 0, 4) };
    let table = s.top();
    for (name, f) in [
        (c"send", lua_send as CFn),
        (c"fontsReady", fonts_ready),
        (c"watchDrafts", drafts::watch),
        (c"importPlan", import_assets::publish_plan),
        (c"importSources", import_assets::sources),
        (c"latestTextVersion", text_doc_editor::latest_version),
        (c"validationEdges", import_assets::validation_edges),
        (c"voxelBrush", voxel_brush::apply),
        (c"terrainGenerate", voxel_brush::generate::apply),
        (c"terrainImage", voxel_brush::terrain_image),
        (c"textMapPath", text_doc_editor::map_path),
        (c"event", lua_event),
        (c"echo", log::echo),
        (c"scriptText", language::text),
        (c"scriptDone", language::done),
        (c"scriptEditor", language::editor),
        (c"scriptCaret", language::caret),
        (c"scriptAsk", language::ask),
        (c"scriptIssues", language::issues),
        (c"scriptRules", language::rules),
        (c"cameraChanged", lua_camera_changed),
        (c"post", lua_post),
        (c"restart", reload::everywhere),
        (c"debuggable", lua_debuggable),
        (c"stands", lua_stands),
        (c"globals", lua_globals),
        (c"prepareRecording", lua_prepare_recording),
        (c"titles", lua_titles),
        (c"buttons", lua_buttons),
        (c"assetWindow", lua_asset_window),
        (c"guiId", lua_gui_id),
        (c"selectionColors", lua_selection_colors),
        (c"id", lua_id),
        (c"explorerRemote", explorer_remote),
        (c"audioPins", lua_audio_pins),
        (c"audioRolloff", lua_audio_rolloff),
        (c"audioIds", lua_audio_ids),
        (c"attachmentAxes", constraint_tool::axes),
        (c"attachmentGhost", constraint_tool::ghost),
        (c"attachmentTurn", constraint_tool::turn),
        (c"hold", lua_hold),
        (c"step", lua_step),
        (c"plugins", lua_plugins),
        (c"widget_changed", lua_widget_changed),
        (c"plugin_hover", lua_plugin_hover),
        (c"compile", compile),
        (c"inTeam", lua_in_team),
        (c"heard", team_changes::lua_heard),
        (c"watchAttributes", team_changes::watch),
        (c"attributed", team_changes::attributed),
        (c"keepChanges", team_changes::keep),
        (c"command", command),
        (c"commandResult", command_result),
        (c"setting", setting),
        (c"localeName", locale_name),
        (c"snapRuler", drag_snap::ruler),
        (c"curvedPoint", drag_snap::curved_point),
        (c"limitScale", drag_snap::limit_scale),
        (c"limitTransform", drag_snap::limit_transform),
        (c"meshEdge", drag_snap::mesh_edge),
        (c"primitiveEdge", drag_snap::primitive_edge),
        (c"softSnaps", drag_snap::soft_snaps),
        (c"surfaceSnap", drag_snap::surface),
        (c"terrainSnap", drag_snap::terrain),
        (c"workplaneSnap", drag_snap::workplane),
        (c"trace", lua_trace),
        (c"posed", lua_posed),
        (c"loginRequested", login_page::REQUESTED),
    ] {
        unsafe { (a.pushcclosurek)(t, f, c"renium".as_ptr(), 0, std::ptr::null()) };
        s.set(table, name);
    }
    s.field(REGISTRY, c"renium.objs");
    s.set(table, c"objs");
    s.field(REGISTRY, c"renium.ids");
    s.set(table, c"ids");
    if key == c"renium.tour" {
        // SetTutorialLimits is shared by the tour and the Toolbox in the same Edit VM.
        s.field(REGISTRY, c"renium.lua");
        s.set(table, c"editor");
        unsafe { (a.pushcclosurek)(t, lua_tour_camera, c"camera".as_ptr(), 0, std::ptr::null()) };
        s.set(table, c"camera");
    }
    unsafe { (a.pushboolean)(t, standalone as c_int) };
    s.set(table, c"standalone");
    if !standalone
        && (!test || source == COMMAND)
        && crate::headless::no_shell()
        && let Ok(exe) = std::env::current_exe()
        && let Ok(flags) = std::fs::read_to_string(exe.with_file_name("plugin-flags.json"))
    {
        s.str(&flags);
        s.set(table, c"pluginFlags");
        // A separate server or client is its own document, but runs the test plugins.
        unsafe { (a.pushboolean)(t, crate::headless::tested() as c_int) };
        s.set(table, c"child");
    }
    unsafe { (a.pushboolean)(t, test as c_int) };
    s.set(table, c"test");
    unsafe { (a.pushboolean)(t, crate::headless::on() as c_int) };
    s.set(table, c"headless");
    s.field(REGISTRY, c"renium.waitForSlider");
    s.set(table, c"waitForSlider");
    unsafe { (a.pushboolean)(t, crate::headless::no_shell() as c_int) };
    s.set(table, c"noShell");
    unsafe { (a.pushboolean)(t, HOLD.get().is_some() as c_int) };
    s.set(table, c"holds");
    s.dup(chunk);
    s.dup(table);
    unsafe { (a.call)(t, 1, 1) };
    s.set(REGISTRY, key);
}

/// CFrame.lookAt(position, target); a target straight above or below leaves it as it is.
fn aim(cf: &mut [f32; 12], target: [f32; 3]) {
    let mut look = [0, 1, 2].map(|i| target[i] - cf[i]);
    let (length, flat) = (
        look.map(|v| v * v).iter().sum::<f32>().sqrt(),
        look[0].hypot(look[2]),
    );
    if flat <= length * 1e-3 || length == 0. {
        return;
    }
    look = look.map(|v| v / length);
    let [x, y, z] = look;
    let right = [-z * length / flat, 0., x * length / flat];
    let up = [-y * right[2], right[2] * x - right[0] * z, y * right[0]];
    for i in 0..3 {
        cf[3 + i * 3..6 + i * 3].copy_from_slice(&[right[i], up[i], -look[i]]);
    }
}

unsafe extern "C-unwind" fn lua_camera_changed(l: L) -> c_int {
    if tracked(l) {
        execute(l, 0, Job::QueryCamera);
    }
    0
}

/// TutorialStep runs on RenderStepped. Send just the resulting CFrame, keeping
/// JSON and the full camera/settings query out of the interpolation loop.
unsafe extern "C-unwind" fn lua_tour_camera(l: L) -> c_int {
    if tracked(l) {
        let last = unsafe { (api().toboolean)(l, 2) } != 0;
        send(
            0,
            renium_ipc::Message::TourCamera(read_cframe(S(l), 1), last),
        );
    }
    0
}

/// Push `source` compiled by the engine's `loadstring`, or raise its error.
fn compiled(s: S, source: &str) {
    unsafe { (api().pushcclosurek)(s.0, compile, c"renium".as_ptr(), 0, std::ptr::null()) };
    s.str(source);
    s.str("=renium");
    unsafe { (api().call)(s.0, 2, 2) };
    if s.kind(-2) == T_NIL {
        let e = s.text(-1).unwrap_or_default();
        raise(s, &e);
    }
    s.pop(1);
}

unsafe extern "C-unwind" fn locale_name(l: L) -> c_int {
    let s = S(l);
    let code = s.text(1).unwrap_or_default();
    s.str(&crate::qt::locale_name(&code).unwrap_or(code));
    1
}

/// `setting(instance, descriptor, kind, getset, get, set, value...)`: the setting `descriptor`
/// describes, read through its GetSet as Studio's settings dialog reads it, after `value` is
/// written through it when given. A bool or number comes back as itself, a Color3 as its three
/// components, a QFont or QDir as the text Studio's items show.
unsafe extern "C-unwind" fn setting(l: L) -> c_int {
    let s = S(l);
    // An instance's userdata holds its `shared_ptr<Instance>`.
    let instance = unsafe { *((api().topointer)(l, 1) as *const usize) };
    let kind = s.text(3).unwrap_or_default();
    let offsets = [4, 5, 6].map(|i| s.number(i) as u32);
    let top = unsafe { (api().gettop)(l) };
    let new = (top > 6).then(|| {
        if kind == "QDir" || kind == "string" {
            return crate::studio_settings::Input::Text(s.text(7).unwrap_or_default());
        }
        if kind == "QFont" && s.kind(7) == T_STRING {
            return crate::studio_settings::Input::Font(
                s.text(7).unwrap_or_default(),
                s.text(8).unwrap_or_default(),
                s.number(9) as i32,
                unsafe { (api().toboolean)(l, 10) != 0 },
                unsafe { (api().toboolean)(l, 11) != 0 },
            );
        }
        crate::studio_settings::Input::Numbers([7, 8, 9].map(|i| match s.kind(i) {
            T_BOOLEAN => f64::from(unsafe { (api().toboolean)(l, i) }),
            _ => s.number(i),
        }))
    });
    use crate::studio_settings::Setting::*;
    // SAFETY: the settings object and descriptor the shell's spec pairs, with its offsets.
    match unsafe {
        crate::studio_settings::setting(instance, s.number(2) as u32, &kind, offsets, new)
    } {
        Ok(Bool(b)) => unsafe { (api().pushboolean)(l, b as c_int) },
        Ok(Number(n)) => unsafe { (api().pushnumber)(l, n) },
        Ok(Color(c)) => {
            c.iter()
                .for_each(|&v| unsafe { (api().pushnumber)(l, f64::from(v)) });
            return 3;
        }
        Ok(Font(t, family, style, size, strike, underline)) => {
            s.str(&t);
            s.str(&family);
            s.str(&style);
            s.int(i64::from(size));
            unsafe {
                (api().pushboolean)(l, strike as c_int);
                (api().pushboolean)(l, underline as c_int);
            }
            return 6;
        }
        Ok(Text(t)) => {
            s.str(&t);
        }
        Err(e) => raise(s, &e),
    }
    1
}

/// Runs its closure on drop: puts back what a lift changed.
pub(crate) struct Defer<F: FnMut()>(pub(crate) F);
impl<F: FnMut()> Drop for Defer<F> {
    fn drop(&mut self) {
        (self.0)()
    }
}

/// What the calling thread may do now, which starts with its identity.
fn context(l: L) -> *mut u8 {
    // SAFETY: the accessor `loadstring` itself calls first with its L (renium-prep rule).
    unsafe {
        let of: unsafe extern "C-unwind" fn(L) -> *mut u8 =
            std::mem::transmute(CONTEXT.load(Relaxed));
        of(l)
    }
}

/// Takes the RobloxScript capability from the calling thread until the result is dropped.
fn as_user(l: L) -> Defer<impl FnMut()> {
    let bit = 1u8 << CONTEXT_BIT.load(Relaxed);
    let flags = unsafe { context(l).add(CONTEXT_FLAGS.load(Relaxed)) };
    let held = unsafe { *flags } & bit;
    unsafe { *flags &= !bit };
    Defer(move || unsafe { *flags = (*flags & !bit) | held })
}

/// This thread and what it starts belong to no script any more. The engine ends all threads and
/// listeners of a script with it, and a game can destroy even Roblox's own, on whose threads Renium's code
/// begins, by `ScriptContext:ClearAllChildren()` for example. What has none ends with the whole Luau state.
unsafe fn leave_script(l: L) {
    let [data, ..] = *IDENTITY.get().unwrap();
    // SAFETY: the engine's data of live threads. The thread that made this one also has the list
    // it leaves, so that is not the last reference to it.
    unsafe {
        let data = |l: L| *((l as usize + data as usize) as *const *mut u8);
        if let Some(script) = *THREAD_SCRIPT.get().unwrap() {
            let [_, count] = (data(l).add(script) as *mut [usize; 2]).replace([0; 2]);
            if count != 0 {
                crate::release_weak(count);
            }
        }
        if crate::fixed::has(0x3ac6ff0) {
            let main: unsafe extern "C" fn(L) -> L =
                std::mem::transmute(crate::fixed::at(0x3ac6ff0));
            // The counted list of what ends with the thread's script.
            let field = crate::fixed::field(0x3ac6ff0, 0x28);
            let list = *(data(main(l)).add(field) as *const *const AtomicI32);
            (*list).fetch_add(1, Relaxed);
            let left = (data(l).add(field) as *mut *const AtomicI32).replace(list);
            (*left).fetch_sub(1, AcqRel);
        }
    }
}

/// `command(thread)`: `coroutine.resume` with the identity of Studio's command bar, which the
/// modules it requires and the threads it starts take over. The engine refuses RobloxScript
/// threads `loadstring` and `require` of a person's own modules. Nor does it belong to a script: the
/// engine would begin its warnings and errors with the name of the one Renium's code runs as.
unsafe extern "C-unwind" fn command(l: L) -> c_int {
    const COMMAND_BAR: [u32; 8] = [4, 0, 0, 0, 0, 0, 0, 0];
    const COM: u32 = 7;
    let [data, identity, bytes] = *IDENTITY.get().unwrap();
    /// Puts `new` there, and returns what was.
    unsafe fn swap(at: *mut u32, new: &[u32]) -> Vec<u32> {
        let there = unsafe { std::slice::from_raw_parts_mut(at, new.len()) };
        let held = there.to_vec();
        there.copy_from_slice(new);
        held
    }
    let command_bar = &COMMAND_BAR[..bytes as usize / 4];
    own_work::ran();
    let now = context(l) as *mut u32;
    // SAFETY: the engine's data of a live thread, at the offsets its own `require` reads, and
    // of the one running now.
    let held = unsafe {
        let thread = (api().topointer)(l, 1) as L;
        let data = *((thread as usize + data as usize) as *const *mut u8);
        swap(data.add(identity as usize).cast(), command_bar);
        leave_script(thread);
        swap(now, command_bar)
    };
    let began = std::time::Instant::now();
    let _identity = Defer(|| unsafe {
        swap(now, &held);
        // Once the person ends a command that takes too long, the engine ends whatever else runs in
        // this turn (0x47684e0), such as the end of the recording. What has this identity it leaves.
        if began.elapsed().as_secs() > 0 {
            *now = COM;
        }
    });
    let _user = as_user(l);
    let s = S(l);
    s.field(s.global(c"coroutine"), c"resume");
    s.dup(1);
    unsafe { (api().call)(l, 1, 2) };
    if unsafe { (api().toboolean)(l, -2) } == 0
        && let Some(error) = s.text(-1)
    {
        s.pop(1);
        s.str(&(error + &log::stack(s, 1)));
    }
    2
}

/// Whether the open place is edited in Team Create, by the mark its DataModel has. Being a network
/// client says too little: anything that looks up `NetworkClient` turns an edited place into one.
fn in_team(s: S) -> bool {
    let run_service = s.service(c"RunService");
    let is = |name| unsafe { (api().toboolean)(s.0, s.method(run_service, name, 1, |_| 0)) != 0 };
    let (at, mark) = (CLIENT_GATE.load(Relaxed), CLIENT_ALLOW.load(Relaxed));
    is(c"IsEdit")
        && !is(c"IsServer")
        && (at == 0 || mark == 0 || {
            let game = s.global(c"game");
            // SAFETY: an instance's userdata holds its `shared_ptr<Instance>`, and the offset is the
            // one where the engine's `loadstring` reads the mark (renium-prep rule).
            unsafe {
                let game = *((api().topointer)(s.0, game) as *const *const u8);
                *game.add(at).cast::<u32>() as usize == mark
            }
        })
}

unsafe extern "C-unwind" fn lua_in_team(l: L) -> c_int {
    unsafe { (api().pushboolean)(l, in_team(S(l)) as c_int) };
    1
}

/// `compile(source, chunkname)`: the engine's own `loadstring`. It refuses threads holding the
/// RobloxScript capability, so that bit is lifted on the calling thread for this call only.
unsafe extern "C-unwind" fn compile(l: L) -> c_int {
    let _user = as_user(l);
    let s = S(l);
    // A DataModel gates `loadstring` by its role: the server of a test on
    // `ServerScriptService.LoadStringEnabled`, a network client on a DataModel dword. Anything that
    // looks up `NetworkClient` turns an edited place into a client as well, and then the server of a
    // test no longer says that it is one. The caller's DataModel has its gate lifted for this call
    // only. An instance's userdata holds its `shared_ptr<Instance>`; offsets are the manifest's
    // rules.
    let instance = |obj| unsafe { *((api().topointer)(l, obj) as *const *mut u8) };
    let run_service = s.service(c"RunService");
    let is = |name| unsafe { (api().toboolean)(l, s.method(run_service, name, 1, |_| 0)) != 0 };
    let serves = is(c"IsServer") || {
        let found = s.method(s.global(c"game"), c"FindFirstChildOfClass", 1, |s| {
            s.str("NetworkServer");
            1
        });
        s.kind(found) != T_NIL
    };
    // `IsRunning` is false while a test is paused.
    let server = serves && !is(c"IsEdit");
    // Where one of them is not known in this Studio, the engine says no itself.
    let known = |at: &AtomicUsize| at.load(Relaxed) != 0;
    let _server = (server && known(&LOADSTRING_GATE)).then(|| unsafe {
        let p = instance(s.service(c"ServerScriptService")).add(LOADSTRING_GATE.load(Relaxed));
        let held = std::mem::replace(&mut *p, 1);
        Defer(move || *p = held)
    });
    let client = !serves && known(&CLIENT_GATE) && known(&CLIENT_ALLOW) && is(c"IsClient");
    let _client = client.then(|| unsafe {
        let p = instance(s.global(c"game"))
            .add(CLIENT_GATE.load(Relaxed))
            .cast::<u32>();
        let held = std::mem::replace(&mut *p, CLIENT_ALLOW.load(Relaxed) as u32);
        Defer(move || *p = held)
    });
    s.global(c"loadstring");
    s.dup(1);
    s.dup(2);
    unsafe { (api().call)(l, 2, 2) };
    2
}

/// Service calls awaiting their one reply. Their tasks resume only while the engine steps.
static SERVING: std::sync::LazyLock<Mutex<HashMap<u64, usize>>> =
    std::sync::LazyLock::new(Mutex::default);

pub(crate) fn serving_edit() -> bool {
    let vm = EDIT_VM.load(Relaxed);
    SERVING.lock().unwrap().values().any(|&owner| owner == vm)
}

fn retire_vm(slot: &AtomicUsize) {
    let vm = slot.swap(0, Relaxed);
    SERVING.lock().unwrap().retain(|_, owner| *owner != vm);
}

#[path = "voxel_brush.rs"]
mod voxel_brush;

fn send_raw_source(request: u64, id: u64, tab: Option<[&str; 3]>, raw: &[u8]) {
    let lossy;
    let mut source = match std::str::from_utf8(raw) {
        Ok(text) => text,
        Err(_) => {
            lossy = String::from_utf8_lossy(raw);
            lossy.as_ref()
        }
    };
    let limit = renium_ipc::MAX_PAYLOAD / 2;
    while source.len() > limit {
        let (chunk, rest) = source.split_at(source.floor_char_boundary(limit));
        send(
            request,
            renium_ipc::Message::ScriptSourceChunk { id, source: chunk },
        );
        source = rest;
    }
    send(
        request,
        match tab {
            Some([name, class, path]) => renium_ipc::Message::ScriptOpened {
                id,
                name,
                class,
                path,
                source,
            },
            None => renium_ipc::Message::ScriptSource { id, source },
        },
    );
}

/// A yielded command can finish long after its recording has been committed.
unsafe extern "C-unwind" fn command_result(l: L) -> c_int {
    let s = S(l);
    let request = s.number(1) as u64;
    let result = bytes(s, 2);
    if edit_vm(l) && peer_slot().is_none() {
        // Even a change after the last yield must reach status before the answer.
        answer_after_flush(l, request, Reply::Command(result.to_vec()));
    } else {
        send(request, renium_ipc::Message::CommandResult(result));
    }
    0
}

unsafe extern "C-unwind" fn own_test(_: L) -> c_int {
    crate::closing::own_call(true);
    0
}

unsafe extern "C-unwind" fn test_over(l: L) -> c_int {
    // Studio can refuse the call before it makes a request of it.
    crate::closing::own_call(false);
    crate::worker::test_over(S(l).number(1) as u64);
    0
}

/// `send(request, json, after_deltas, body)`: a service reply, sent now or by the next flush.
/// A null reply only acknowledges the request if it waits for deltas.
/// The cloud response and image pixels arrive in a separate binary string.
unsafe extern "C-unwind" fn lua_send(l: L) -> c_int {
    let s = S(l);
    let request = s.number(1) as u64;
    // Request 0 (api.post, debugger commands) has nobody awaiting a reply.
    if request == 0 {
        return 0;
    }
    let raw = if s.kind(2) == T_STRING {
        bytes(s, 2)
    } else {
        &[]
    };
    let after_deltas = unsafe { (api().toboolean)(l, 3) } != 0;
    if raw == b"null" {
        if SERVING.lock().unwrap().remove(&request).is_some() && after_deltas {
            answer_after_flush(l, request, Reply::Acknowledged);
        }
        return 0;
    }
    let parsed = serde_json::from_slice::<crate::service::Out>(raw);
    if let Ok(crate::service::Out::RawSourceStream(id)) = parsed {
        send_raw_source(request, id, None, bytes(s, 4));
        return 0;
    }
    if SERVING.lock().unwrap().remove(&request).is_none() {
        return 0;
    }
    match parsed {
        Ok(crate::service::Out::SlicePixels(source)) => {
            for rgba in bytes(s, 4).chunks(renium_ipc::MAX_PAYLOAD - 256) {
                send(request, renium_ipc::Message::SlicePixels(source, rgba));
            }
        }
        Ok(crate::service::Out::ActionIcon { uri, size }) => send(
            request,
            renium_ipc::Message::ActionIcon {
                uri: &uri,
                size,
                pixels: bytes(s, 4),
            },
        ),
        Ok(crate::service::Out::AssetResult) => crate::service::asset_result(request, bytes(s, 4)),
        Ok(crate::service::Out::RawSource(id, name, class, path)) => {
            send_raw_source(request, id, Some([&name, &class, &path]), bytes(s, 4))
        }
        Ok(crate::service::Out::RawSourceDone) => {}
        // worker::send splits oversized cloud replies into contiguous ReplyPart frames.
        Ok(
            out @ (crate::service::Out::Cloud(_)
            | crate::service::Out::SceneSnapshot
            | crate::service::Out::FlagSnapshot),
        ) => {
            let body = bytes(s, 4);
            if let crate::service::Out::Cloud(status) = out {
                send(request, renium_ipc::Message::CloudResponse { status, body });
            } else {
                let parts = body.chunks(renium_ipc::MAX_PAYLOAD - 256);
                let n = parts.len();
                for (i, data) in parts.enumerate() {
                    let last = i + 1 == n;
                    send(
                        request,
                        if matches!(out, crate::service::Out::FlagSnapshot) {
                            renium_ipc::Message::FlagSnapshot { data, last }
                        } else {
                            renium_ipc::Message::SceneSnapshot { data, last }
                        },
                    );
                }
            }
        }
        Ok(mut out) => {
            match &mut out {
                crate::service::Out::Animation(data) => animation_graph::ordered_inputs(l, data),
                crate::service::Out::AvatarSettings(state) if state["loaded"] == true => {
                    avatar_save::input_flags(l, state);
                }
                crate::service::Out::Materials(catalog) => material_override_status(l, catalog),
                crate::service::Out::ScriptIndex { paths, .. } => order_script_paths(l, paths),
                crate::service::Out::Styles(data) => style_editor::inherited_tokens(l, data),
                crate::service::Out::GuiLayout { objects, .. } => ui_editor::content(l, objects),
                _ => {}
            }
            finish_service_reply(l, request, out, after_deltas)
        }
        Err(e) => {
            let preview = String::from_utf8_lossy(&raw[..raw.len().min(200)]);
            fail(request, &format!("service reply {preview}: {e}"));
        }
    }
    0
}

// FindReplaceTasker compares the UTF-8 name, then the 16 raw ScriptGuid bytes.
// Only ties need a GUID lookup. Resolve them here without widening the IPC rows.
fn order_script_paths(l: L, paths: &mut [(u64, String, String, u32)]) {
    paths.sort_by(|a, b| a.1.cmp(&b.1));
    let mut ties = paths
        .chunk_by_mut(|a, b| a.1 == b.1)
        .filter(|g| g.len() > 1)
        .peekable();
    if ties.peek().is_none() {
        return;
    }
    let mut keys = Vec::new();
    if let Err(error) = run(l, |t| {
        let s = S(t);
        // Read the non-scriptable ScriptGuid through Studio's property descriptor.
        let validation = s.service(c"UGCValidationService");
        let objs = s.field(REGISTRY, c"renium.objs");
        for group in &mut ties {
            for (id, _, class, name) in group.iter_mut() {
                let guid = s.method(validation, c"GetPropertyValue", 1, |s| {
                    instance_with(s, objs, *id);
                    s.str("ScriptGuid");
                    2
                });
                // Studio decodes hex in text order, including the first three fields.
                let mut key = [0; 32];
                let digits = bytes(s, guid).iter().filter(|d| d.is_ascii_hexdigit());
                for (out, digit) in key.iter_mut().zip(digits) {
                    *out = digit.to_ascii_uppercase();
                }
                keys.push((key, *id, std::mem::take(class), *name));
                s.truncate(objs);
            }
            keys.sort_unstable();
            for (row, (_, id, class, name)) in group.iter_mut().zip(keys.drain(..)) {
                (row.0, row.2, row.3) = (id, class, name);
            }
        }
    }) {
        line(format_args!(
            "luau: script index GUID lookup failed: {error}"
        ));
    }
}

const OVERRIDE_PROPERTIES: &CStr = c"renium.overrideProperties";

fn override_status(s: S, service: c_int, base: c_int) -> Option<String> {
    let status = s.method(service, c"GetOverrideStatus", 1, |s| {
        s.dup(base);
        1
    });
    s.text(s.field(status, c"Name"))
        .filter(|name| matches!(name.as_str(), "Error" | "Warning"))
}

// MaterialServiceController tracks both the override name and its validity.
// The Changed signal carries a property name, OverrideStatusChanged an EnumItem.
unsafe extern "C-unwind" fn on_override_changed(l: L) -> c_int {
    use renium_ipc::materials::{Generation, Material};
    if !tracked(l) {
        return 0;
    }
    let s = S(l);
    let base = if let Some(property) = s.text(1) {
        s.field(s.field(REGISTRY, OVERRIDE_PROPERTIES), &cstr(&property))
    } else {
        1
    };
    if s.kind(base) == T_NIL {
        return 0;
    }
    let service = s.service(c"MaterialService");
    let variant = s.method(service, c"GetBaseMaterialOverride", 1, |s| {
        s.dup(base);
        1
    });
    let material = Material {
        base: s.text(s.field(base, c"Name")).unwrap_or_default(),
        variant: s.text(variant).unwrap_or_default(),
    };
    let status = override_status(s, service, base);
    send(
        0,
        renium_ipc::Message::Generation(Generation::OverrideChanged(material, status)),
    );
    0
}

fn material_override_status(l: L, catalog: &mut renium_ipc::materials::MaterialCatalog) {
    let _ = run(l, |t| {
        let s = S(t);
        let service = s.service(c"MaterialService");
        let subscribe = s.kind(s.field(REGISTRY, OVERRIDE_PROPERTIES)) == T_NIL;
        if subscribe {
            unsafe { (api().createtable)(t, 0, 0) };
        }
        let properties = s.top();
        let materials = s.field(s.global(c"Enum"), c"Material");
        for m in catalog.materials.iter().filter(|m| m.variant.is_empty()) {
            let base = s.field(materials, &cstr(&m.base));
            if subscribe {
                s.dup(base);
                s.set(properties, &cstr(&format!("{}Name", m.base)));
            }
            if let Some(name) = override_status(s, service, base) {
                catalog.override_status.insert(m.base.clone(), name);
            }
            s.truncate(materials);
        }
        if subscribe {
            s.dup(properties);
            s.set(REGISTRY, OVERRIDE_PROPERTIES);
            connect(s, service, c"OverrideStatusChanged", on_override_changed);
            connect(s, service, c"Changed", on_override_changed);
        }
    });
}

fn finish_service_reply(l: L, request: u64, out: crate::service::Out, flush_first: bool) {
    if flush_first {
        answer_after_flush(l, request, Reply::Service(out));
    } else {
        crate::service::send(request, &out);
    }
}

/// `event(json, request?)`: unsolicited data or an intermediate page. Only the
/// final `send` completes a service request and releases its engine wake lock.
unsafe extern "C-unwind" fn lua_event(l: L) -> c_int {
    let s = S(l);
    let request = if s.top() > 1 { s.number(2) as u64 } else { 0 };
    let raw = if s.kind(1) == T_STRING {
        bytes(s, 1)
    } else {
        &[]
    };
    match serde_json::from_slice::<crate::service::Out>(raw) {
        Ok(crate::service::Out::InputModel(_)) if !tracked(l) => {}
        Ok(crate::service::Out::RawSource(id, name, class, path)) => {
            send_raw_source(request, id, Some([&name, &class, &path]), bytes(s, 3))
        }
        Ok(crate::service::Out::RawSourceStream(id)) => {
            send_raw_source(request, id, None, bytes(s, 3))
        }
        Ok(crate::service::Out::ScriptDiff(name, len)) => {
            let (old, new) = bytes(s, 3).split_at(len);
            let message = renium_ipc::Message::ScriptDiff {
                name: &name,
                old: &String::from_utf8_lossy(old),
                new: &String::from_utf8_lossy(new),
            };
            send(request, message);
        }
        Ok(crate::service::Out::ActionIcon { uri, size }) => send(
            request,
            renium_ipc::Message::ActionIcon {
                uri: &uri,
                size,
                pixels: bytes(s, 3),
            },
        ),
        Ok(out) => crate::service::send(request, &out),
        Err(e) => {
            let preview = String::from_utf8_lossy(&raw[..raw.len().min(200)]);
            line(format_args!("luau: event {preview}: {e}"));
        }
    }
    0
}

/// Wake the plugin observers once the relay can be paired to its PluginGui.
pub fn widget_titles_changed() {
    let tell = |name| {
        let (args, raw) = (String::new(), Raw(Vec::new()));
        submit(0, Job::Lua { name, args, raw });
    };
    if DOCUMENT.load(Relaxed) != 0 {
        tell("_pluginTitles");
    }
    if SHOWN.load(Acquire) != 0 {
        tell("_panels");
    }
}

/// `titles()`: relay id -> dock title of every plugin widget the engine draws.
unsafe extern "C-unwind" fn lua_titles(l: L) -> c_int {
    let s = S(l);
    unsafe { (api().createtable)(l, 0, 0) };
    let table = s.top();
    for (id, title) in crate::frame::titles() {
        s.str(&title);
        with_cstr(&id, |k| s.set(table, k));
    }
    1
}

static SELECTION_COLORS: AtomicUsize = AtomicUsize::new(0);

/// The step of Studio's `SelectionColorController`, which runs with a window that is never here: the
/// renderer takes the colors of the settings. The controller keeps the time from step to step.
unsafe extern "C-unwind" fn lua_selection_colors(_: L) -> c_int {
    static CONTROLLER: Mutex<[u64; 7]> = Mutex::new([0; 7]);
    let step = SELECTION_COLORS.load(Relaxed);
    if step != 0 {
        // SAFETY: a method of the class prep checked, over its fields as its constructor leaves them.
        unsafe {
            std::mem::transmute::<usize, extern "C" fn(*mut u64)>(step)(
                CONTROLLER.lock().unwrap().as_mut_ptr(),
            );
        }
    }
    0
}

unsafe extern "C-unwind" fn lua_window_input(l: L) -> c_int {
    let panel = S(l).text(1).unwrap_or_default();
    let click = unsafe { (api().toboolean)(l, 2) != 0 };
    let changed = crate::plugins::virtual_window(panel, click);
    unsafe { (api().pushboolean)(l, changed.into()) };
    1
}

/// `clock(seconds)`: see touch.rs.
unsafe extern "C-unwind" fn lua_touch_clock(l: L) -> c_int {
    crate::touch::allow(S(l).number(1));
    0
}

/// `pose(part, x, y, z, R00, .., R22)`: where the headset or a hand is, as `UserCFrame` numbers them.
unsafe extern "C-unwind" fn lua_pose(l: L) -> c_int {
    let s = S(l);
    let [x, y, z, turn @ ..]: [f32; 12] = std::array::from_fn(|i| s.number(i as c_int + 2) as f32);
    let mut at = [0.; 12];
    at[..9].copy_from_slice(&turn);
    at[9..].copy_from_slice(&[x, y, z]);
    let part = s.number(1) as u32;
    let service = s.service(c"VRService");
    // SAFETY: an Instance userdata holds its shared_ptr.
    let service = unsafe { *((api().topointer)(l, service) as *const usize) };
    crate::headless::pose(service, part, &at);
    0
}

/// The jobs of [`lua_studio`] have this in their number, and `send` keeps what comes of them.
const ASIDE: u64 = 1 << 52;
type Asides = (u64, HashMap<u64, Option<String>>);
static ASIDES: std::sync::LazyLock<Mutex<Asides>> =
    std::sync::LazyLock::new(|| Mutex::new((ASIDE, HashMap::new())));

/// `studio(args)` gives the service "controller" a job, in the DataModel that has Studio's components, and
/// returns its number, 0 with a second argument; `studio(number)` whether that is done, and what went wrong.
unsafe extern "C-unwind" fn lua_studio(l: L) -> c_int {
    let s = S(l);
    if s.kind(1) == T_STRING {
        let mut asides = ASIDES.lock().unwrap();
        // Behind the test's end nobody asks for it.
        let number = if s.top() == 1 {
            asides.0 += 1;
            asides.0
        } else {
            0
        };
        drop(asides);
        let (name, args) = ("controller", s.text(1).unwrap_or_default());
        let raw = Raw(Vec::new());
        submit(number, Job::Lua { name, args, raw });
        s.num(number as f64);
        return 1;
    }
    let done = ASIDES.lock().unwrap().1.remove(&(s.number(1) as u64));
    unsafe { (api().pushboolean)(l, done.is_some().into()) };
    let Some(Some(why)) = done else { return 1 };
    s.str(&why);
    2
}

unsafe extern "C-unwind" fn lua_drag_input(l: L) -> c_int {
    let s = S(l);
    let dragging = crate::plugins::virtual_drag(
        s.text(1).unwrap_or_default(),
        s.number(2) as f32,
        s.number(3) as f32,
        s.number(4) as u8,
    );
    unsafe { (api().pushboolean)(l, dragging.into()) };
    1
}

/// The DataModels whose plugins have asked for the window of assets, the last one at the end.
static ASSET_WINDOWS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

fn asset_window() -> Kind {
    let last = ASSET_WINDOWS.lock().unwrap().last().copied();
    let of_test = |vm: &AtomicUsize| Some(vm.load(Relaxed)) == last;
    match PLAY_VMS.iter().position(of_test) {
        Some(0) => Kind::PlayServer,
        Some(_) => Kind::PlayClient,
        None => Kind::Edit,
    }
}

/// `assetWindow(open)`: this DataModel has asked for the window, or it is closed.
unsafe extern "C-unwind" fn lua_asset_window(l: L) -> c_int {
    let (own, open) = (global_of(l), unsafe { (api().toboolean)(l, 1) != 0 });
    let mut windows = ASSET_WINDOWS.lock().unwrap();
    windows.retain(|&vm| vm != own);
    if open {
        windows.push(own);
    }
    0
}

/// `buttons(request)`: the start page of a test's own process answers with the plugins' buttons.
unsafe extern "C-unwind" fn lua_buttons(l: L) -> c_int {
    let request = S(l).number(1) as u64;
    if let Err(e) = crate::plugins::buttons(request) {
        fail(request, &e);
    }
    0
}

/// `guiId(gui)`: the id a `PluginGui` was made with.
unsafe extern "C-unwind" fn lua_gui_id(l: L) -> c_int {
    let s = S(l);
    let at = GUI_ID.load(Relaxed);
    if at == 0 {
        return 0;
    }
    // SAFETY: a live PluginGui's `shared_ptr`, and the field prep read in its class's own code.
    let id =
        unsafe { crate::beta_features::string(*((api().topointer)(l, 1) as *const usize) + at) };
    s.str(&id);
    1
}

// WiringUtil: one class gives its pin capabilities, two give the source/target order.
unsafe extern "C-unwind" fn lua_audio_pins(l: L) -> c_int {
    let s = S(l);
    let class = |i| std::str::from_utf8(bytes(s, i)).unwrap_or_default();
    if s.top() == 2 {
        let Some([a, b]) = renium_ipc::audio::endpoints(class(1), class(2)) else {
            return 0;
        };
        s.int(a as i64 + 1);
        s.int(b as i64 + 1);
        return 2;
    }
    let name = class(1);
    let Some(&(_, input, output)) = renium_ipc::audio::NODES.iter().find(|n| n.0 == name) else {
        return 0;
    };
    unsafe {
        (api().pushboolean)(l, input.into());
        (api().pushboolean)(l, output.into());
    }
    2
}

// SoundUtil.serializeRolloffMode samples the three non-linear modes at 101 points.
unsafe extern "C-unwind" fn lua_audio_rolloff(l: L) -> c_int {
    let s = S(l);
    let mode = s.text(1).unwrap_or_default();
    let (near, far) = (s.number(2), s.number(3));
    let steps = if mode == "Linear" { 1 } else { 100 };
    unsafe { (api().createtable)(l, 0, steps + 1) };
    let table = s.top();
    for i in 0..=steps {
        let t = f64::from(i) / f64::from(steps);
        let x = t * far + (1. - t) * near;
        let gain = if x >= far {
            0.
        } else {
            let square = (1. - (x - near) / (far - near)).powi(2);
            match mode.as_str() {
                "Linear" => 1.,
                "LinearSquare" => square,
                "Inverse" => near / x,
                "InverseTapered" => (near / x).min(square),
                _ => break,
            }
        };
        s.num(x);
        s.num(gain);
        unsafe { (api().rawset)(l, table) };
    }
    1
}

/// Read Source in place so only matching references enter the JSON and IPC batches.
unsafe extern "C-unwind" fn lua_audio_ids(l: L) -> c_int {
    let s = S(l);
    let ids = crate::audio_discovery::assets(
        std::str::from_utf8(bytes(s, 1)).unwrap_or_default(),
        std::str::from_utf8(bytes(s, 2)).unwrap_or_default(),
        unsafe { (api().toboolean)(l, 3) } != 0,
    );
    if ids.is_empty() {
        return 0;
    }
    unsafe { (api().createtable)(l, ids.len() as c_int, 0) };
    let list = s.top();
    for (i, id) in ids.into_iter().enumerate() {
        s.int(i as i64 + 1);
        s.num(id as f64);
        unsafe { (api().rawset)(l, list) };
    }
    1
}

/// `hold(ms)`: keep the engine stepping at least this long, so Heartbeat samples audio that
/// plays without other engine work.
unsafe extern "C-unwind" fn lua_hold(l: L) -> c_int {
    crate::frame::hold(S(l).number(1) as u64);
    0
}

/// `step(ms)`: the same without drawing, for what the services do after a plugin changed something.
unsafe extern "C-unwind" fn lua_step(l: L) -> c_int {
    crate::frame::step(S(l).number(1) as u64, true);
    0
}

/// `plugins(cloud)`: Studio reports cloud plugins, local ones live in PluginsDir. Are there any?
unsafe extern "C-unwind" fn lua_plugins(l: L) -> c_int {
    let cloud = unsafe { (api().toboolean)(l, 1) } != 0;
    let any = cloud || crate::plugins::has_local_plugins();
    crate::frame::set_plugins(any);
    unsafe { (api().pushboolean)(l, any as c_int) };
    1
}

/// `widget_changed(id)`: a plugin's open gui no longer looks like its last frame.
unsafe extern "C-unwind" fn lua_widget_changed(l: L) -> c_int {
    if let Some(id) = S(l).text(1) {
        crate::frame::widget_changed(&id);
    }
    0
}

/// `plugin_hover(over)`: `Message::PluginHover`.
unsafe extern "C-unwind" fn lua_plugin_hover(l: L) -> c_int {
    let over = unsafe { (api().toboolean)(l, 1) } != 0;
    reply(0, renium_ipc::Message::PluginHover(over));
    0
}

/// Only Team Create needs the plugin's RCC protocol.
unsafe extern "C-unwind" fn explorer_remote(l: L) -> c_int {
    let Ok(path) = std::env::current_exe() else {
        return 0;
    };
    let Ok(source) = std::fs::read_to_string(path.with_file_name("explorer_remote.luau")) else {
        return 0;
    };
    S(l).str(&source);
    1
}

/// `id(instance)` assigns on first sight. `id()` reserves a row id without
/// inventing an Instance in the document (a streamed-out Explorer child).
unsafe extern "C-unwind" fn lua_id(l: L) -> c_int {
    let s = S(l);
    let id = if s.top() == 0 {
        NEXT_ID.fetch_add(1, Relaxed)
    } else {
        id_of(s, 1)
    };
    unsafe { (api().pushnumber)(l, id as f64) };
    1
}

/// One output line: `Enum.MessageType` value, text, Unix milliseconds, the DataModel's role, that
/// the engine itself says it, and its instances and tables.
fn output(
    kind: u32,
    text: &str,
    timestamp_ms: u64,
    role: Option<renium_ipc::PlayRole>,
    engine: Option<bool>,
    [names, tables]: [&[[u32; 3]]; 2],
    source: Option<(&str, u32)>,
) {
    use renium_ipc::OutputLevel::*;
    // Studio tells Roblox where the camera was when a place closes. Without internet it says so two
    // seconds later, in the next place.
    // And a session without a window is not given the person's plugins.
    let no_plugins = || {
        let key = "Studio.App.PluginLoader.CloudLoadFailedFmt1";
        let english = "Failed to load installed plugins from cloud";
        crate::headless::on()
            && crate::fs::own_plugins().is_none()
            && crate::texts::says(text, key, english)
    };
    if engine == Some(true) && (text.starts_with("Failed to store camera position") || no_plugins())
    {
        return line(format_args!("{text}"));
    }
    let level = match kind {
        1 => Info,
        2 => Warning,
        3 => {
            // MessageOut lacks an origin. Keep its save diagnostics, but never let a
            // known script error trigger a retry or supply the reason for a failed save.
            if engine != Some(false) {
                if crate::worker::save_waits(text) {
                    return line(format_args!("{text}"));
                }
                crate::message_box::save_error(text);
            }
            Error
        }
        _ => Print,
    };
    let engine = engine.unwrap_or(false);
    let marked = !names.is_empty() || !tables.is_empty();
    let message = if engine || marked || source.is_some() {
        renium_ipc::Message::LogMessage {
            level,
            timestamp_ms,
            text,
            role,
            engine,
            names: names.into(),
            tables: tables.into(),
            source,
        }
    } else {
        renium_ipc::Message::OutputMessage {
            level,
            timestamp_ms,
            text,
            role,
        }
    };
    send(0, message);
}

/// The test session: its state and requested mode. While it is not stopped the engine steps
/// freely, as Studio does.
static PLAY: Mutex<(renium_ipc::PlayState, renium_ipc::PlayMode)> =
    Mutex::new((renium_ipc::PlayState::Stopped, renium_ipc::PlayMode::Solo));
static PLAYING: AtomicBool = AtomicBool::new(false);
static PLAY_RUNNING: AtomicBool = AtomicBool::new(false);
static PLAY_PAUSED: AtomicBool = AtomicBool::new(false);

pub fn play_state() -> renium_ipc::PlayState {
    PLAY.lock().unwrap().0
}

pub fn play_active() -> bool {
    PLAY_RUNNING.load(Acquire) && !PLAY_PAUSED.load(Acquire)
}

/// Scripts stopped in a frame by the debugger, as the last Debug event reported.
static DEBUG_STOPPED: AtomicBool = AtomicBool::new(false);
/// The test was ended while its server stood at a breakpoint in the first lines, before its first
/// step: that one comes now, and belongs to no new test.
static LATE: AtomicBool = AtomicBool::new(false);

pub fn debug_stopped() -> bool {
    DEBUG_STOPPED.load(Acquire)
}

pub fn set_debug_stopped(stopped: bool) {
    SIM_SHOWN_PAUSED.store(stopped, Release);
    DEBUG_STOPPED.store(stopped, Release);
}

pub fn set_play_paused(paused: bool) {
    PLAY_PAUSED.store(paused, Release);
    if paused {
        crate::frame::set_streaming(false);
    } else {
        crate::plugins::unpark_now();
        crate::frame::wake();
    }
}

/// False for what another thread overtook: the state stays as that one left it.
pub fn set_play(request: u64, state: renium_ipc::PlayState) -> bool {
    enter_play(request, state, false)
}

/// The test's player goes to another place of the experience: Studio ends both copies of this one and
/// starts that one's. False when a Stop came first.
pub fn change_place() -> bool {
    enter_play(0, renium_ipc::PlayState::Starting, true)
}

fn enter_play(request: u64, state: renium_ipc::PlayState, moves: bool) -> bool {
    use renium_ipc::{PlayMode::Solo, PlayState::Starting};
    let (prev, n) = {
        let mut p = PLAY.lock().unwrap();
        let prev = p.0;
        if !follows(prev, state) || moves && !matches!(prev, renium_ipc::PlayState::Running(_)) {
            return false;
        }
        // The window shows the edited place in between, as Studio does.
        if moves && !crate::headless::no_shell() {
            to_tell(0, renium_ipc::PlayState::Stopped, true);
        }
        if let renium_ipc::PlayState::Running(mode) = state {
            p.1 = mode;
        }
        // Restore the idle delay when leaving Starting, even if Stop won the race.
        if (state == Starting || prev == Starting)
            && crate::headless::no_shell()
            && crate::speed::Speed::RestartPages.on()
        {
            crate::window::reuse_pages(
                state == Starting && p.1 == Solo && crate::frame::test_ending(),
            );
        }
        p.0 = state;
        (prev, to_tell(request, state, true))
    };
    use renium_ipc::PlayState::{Stopped, Stopping};
    if moves || matches!(state, Stopping | Stopped) {
        due_threads::stops();
        stands::ends();
    }
    if state != Starting {
        crate::closing::driven(false);
    }
    if moves || state == Stopped {
        crate::window::clear_mouse_lock();
        if matches!(
            prev,
            renium_ipc::PlayState::Running(renium_ipc::PlayMode::Solo | renium_ipc::PlayMode::Here)
        ) {
            crate::frame::mark_play_closing();
        }
        crate::frame::on_play_stopped();
        // A panel reuses its input objects until Play changes the view. Their small
        // Lua wrappers can hold native pages long before the plugin VM grows 512 KiB.
        if PANEL_INPUT.swap(false, Relaxed) {
            PLUGIN_AT.store(1, Relaxed);
        }
        FOCUS.store(0, Release);
        // The document's tree, selection and history are the shell's again.
        if SHOWN.swap(0, AcqRel) != 0 {
            forget_changes();
            record(|d| d.selection = true);
        }
        let ends = |vm: &usize| PLAY_VMS.iter().any(|of| of.load(Relaxed) == *vm);
        ASSET_WINDOWS.lock().unwrap().retain(|vm| !ends(vm));
        PLAY_VMS.iter().for_each(retire_vm);
        bytecode::clear();
        images::test_over();
        // What a test leaves in the place belongs to no undo step.
        FIRST_RECORDING.store(true, Relaxed);
        {
            let mut queues = SIM.lock().unwrap();
            *queues = Default::default();
            SIM_PENDING.store(0, Release);
        }
        SIM_PAUSED.iter().for_each(|p| p.store(false, Relaxed));
        SIM_SHOWN_PAUSED.store(false, Release);
        clear_queue(Kind::Play);
        clear_queue(Kind::PlayClient);
        clear_queue(Kind::PlayServer);
        // Studio can announce EditModeActive after the next Edit command.
        if crate::headless::no_shell() && prev != state && !moves {
            submit(0, Job::RestoreQuality);
        }
        log::ended();
    }
    if state == Starting {
        crate::frame::on_play_starting();
        // Making room can take longer than it takes the main thread to accept Stop.
        if request == 0 && play_state() != state {
            return false;
        }
    }
    if !matches!(state, renium_ipc::PlayState::Running(_)) {
        PLAY_PAUSED.store(false, Release);
        let stood = DEBUG_STOPPED.swap(false, AcqRel);
        if stood && state != renium_ipc::PlayState::Starting {
            crate::worker::ends_standing();
            if prev == renium_ipc::PlayState::Starting {
                LATE.store(true, Release);
            }
        }
        crate::frame::set_streaming(false);
    }
    tell_plays(n);
    submit_commands();
    crate::frame::wake();
    true
}

/// A state that is still to be told: its number, the request that it answers, and whether it is new.
type Untold = (u64, u64, renium_ipc::PlayState, bool);

/// In the order in which they came. Two threads can change the state one right after the other. Told
/// the other way round, "stopping" after "stopped" would have everybody wait for a test that is over.
static UNTOLD: Mutex<Vec<Untold>> = Mutex::new(Vec::new());

/// The caller holds the lock of `PLAY`.
fn to_tell(request: u64, state: renium_ipc::PlayState, new: bool) -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let n = LAST.fetch_add(1, Relaxed) + 1;
    UNTOLD.lock().unwrap().push((n, request, state, new));
    n
}

/// Tell the state number `n`, after all before it.
fn tell_plays(n: u64) {
    static TELLS: Mutex<()> = Mutex::new(());
    let _one = TELLS.lock().unwrap();
    loop {
        let mut untold = UNTOLD.lock().unwrap();
        if untold.first().is_none_or(|next| next.0 > n) {
            return;
        }
        let (_, request, state, new) = untold.remove(0);
        drop(untold);
        if new {
            PLAYING.store(state != renium_ipc::PlayState::Stopped, Release);
            let running = matches!(state, renium_ipc::PlayState::Running(_));
            PLAY_RUNNING.store(running, Release);
        }
        line(format_args!("play: {state:?}"));
        send(request, renium_ipc::Message::PlayStateChanged(state));
    }
}

/// Answer a request with the state.
pub fn tell_play(request: u64) {
    let n = {
        let p = PLAY.lock().unwrap();
        to_tell(request, p.0, false)
    };
    tell_plays(n);
}

/// A test that is not over yet is about to end by itself.
pub fn tell_ending() {
    use renium_ipc::{PlayMode, PlayState};
    let n = {
        let p = PLAY.lock().unwrap();
        if !matches!(p.0, PlayState::Running(PlayMode::Server { .. })) {
            return;
        }
        to_tell(0, PlayState::Stopping, false)
    };
    tell_plays(n);
}

/// Stop can win the race with a plugin test's first step on another thread, and lose the one with a
/// test that ends by itself.
fn follows(prev: renium_ipc::PlayState, state: renium_ipc::PlayState) -> bool {
    use renium_ipc::PlayState::{Running, Starting, Stopped, Stopping};
    match state {
        Running(_) => prev == Starting,
        Stopping => prev != Stopped,
        _ => true,
    }
}

/// A plugin started the test, through StudioTestService.
fn plugin_started() {
    set_play(0, renium_ipc::PlayState::Starting);
    crate::worker::follow_session();
}

/// A script stands still. At a breakpoint in the first lines of a server that comes before the step
/// which tells of a plugin's test.
pub fn on_stands() {
    if play_state() == renium_ipc::PlayState::Stopped && crate::closing::asked() {
        plugin_started();
    }
}

/// A test DataModel's first elevated VM: the session runs.
fn play_running() {
    crate::worker::on_play_accepted();
    let (state, mode) = *PLAY.lock().unwrap();
    if state == renium_ipc::PlayState::Stopped {
        plugin_started();
    }
    crate::frame::on_test_running();
    crate::worker::arrived();
    if matches!(
        state,
        renium_ipc::PlayState::Starting | renium_ipc::PlayState::Stopped
    ) {
        set_play(0, renium_ipc::PlayState::Running(mode));
    }
    let _ = crate::qt::on_main(|| crate::worker::test_has(2));
}

pub fn request_play(mode: renium_ipc::PlayMode) {
    LATE.store(false, Release);
    PLAY.lock().unwrap().1 = mode;
}

pub fn play_mode() -> renium_ipc::PlayMode {
    PLAY.lock().unwrap().1
}

// ---------------------------------------------------------------------------------------
// Change tracking.
//
// One connection per document to `ItemChanged`, `DescendantAdded`, `DescendantRemoving` and
// `Selection.SelectionChanged`. The callbacks only record keys (an id and a property name,
// an added instance, a removed id); `flush` reads the state they name at the start of the
// next step, after the deferred signals fired, then answers the mutation that caused them.
// A change and its reversal, such as a cancelled transaction, therefore produce no delta.
// The client sees:
// - an instance once its parent's children were queried (`renium.open`) or a search
//   returned its path, with the parent it was announced under (`renium.ann`);
// - `Name` of every instance it holds an id for, and every property of instances whose
//   properties it queried.

#[derive(Default)]
struct Deltas {
    changed: Vec<(u64, String)>,
    removed: Vec<u64>,
    selection: bool,
}

static DELTAS: Mutex<Deltas> = Mutex::new(Deltas {
    changed: Vec::new(),
    removed: Vec::new(),
    selection: false,
});
/// Recorded keys await a flush.
static PENDING: AtomicBool = AtomicBool::new(false);
/// Something in the place changed that the shell may not watch, such as a part a plugin colours:
/// the view needs another picture and the history has another step.
static TOUCHED: AtomicBool = AtomicBool::new(false);
/// Mutations answered by the next flush, after their deltas, and whether they are the place's.
/// The last answer of a test can go out with Edit's first step after it.
static REPLIES: Mutex<Vec<(u64, Reply, bool)>> = Mutex::new(Vec::new());
/// The next flush drops recorded property keys: a cancelled transaction's change and revert.
static DISCARD: AtomicBool = AtomicBool::new(false);

enum Reply {
    Committed,
    Acknowledged,
    Command(Vec<u8>),
    /// Committed, but the edit of this property made no undo step. A typed value has changed it
    /// before, as a preview.
    Unrecorded {
        property: String,
        typed: bool,
    },
    Selection,
    /// A `REST` step was undone, or done again; with the job for the step next to it.
    Rest(Job),
    Service(crate::service::Out),
}

fn answer_after_flush(l: L, request: u64, reply: Reply) {
    answer(request, reply, edit_vm(l));
}

fn answer(request: u64, reply: Reply, edit: bool) {
    REPLIES.lock().unwrap().push((request, reply, edit));
    PENDING.store(true, Relaxed);
}
static ADDED: AtomicBool = AtomicBool::new(false);
/// Anything in the shown place changed since its last step.
static SCENE: AtomicBool = AtomicBool::new(false);
static PAGE_GEN: AtomicU64 = AtomicU64::new(0);
/// `(parent_id, page_gen)` for `REGISTRY["renium.page"]`.
static PAGE_CACHE: Mutex<(u64, u64)> = Mutex::new((0, 0));
/// Whether the place has changes to save: `CLEAN`, `CHANGED`, or `SAVING` while everything
/// changed so far is in the save the engine is doing.
static DIRTY: AtomicU8 = AtomicU8::new(CLEAN);
/// The engine was asked to save and hasn't ended it, also when nothing had changed before.
static WRITES: AtomicBool = AtomicBool::new(false);
/// Where the DataModel says itself that it has changes to save, and what it said last.
static UNSAVED: AtomicUsize = AtomicUsize::new(0);
static MARKED: AtomicBool = AtomicBool::new(true);
/// One report per step, separately from Studio's mark which can already be set on open.
static EDITED: AtomicBool = AtomicBool::new(false);
/// The edited place as an Instance.
static EDIT_GAME: AtomicUsize = AtomicUsize::new(0);
/// Its `RunService`.
static EDIT_RUN: AtomicUsize = AtomicUsize::new(0);
const CLEAN: u8 = 0;
const CHANGED: u8 = 1;
const SAVING: u8 = 2;
/// The last `HistoryState` sent: can undo, can redo, dirty.
static HISTORY: Mutex<Option<(bool, bool, bool)>> = Mutex::new(None);
/// Another edit since we last asked Studio for a recovery copy.
pub(crate) static NEEDS_COPY: AtomicBool = AtomicBool::new(true);
/// The last `HistorySteps` sent.
static STEPS: Mutex<[String; 2]> = Mutex::new([String::new(), String::new()]);
static FIRST_RECORDING: AtomicBool = AtomicBool::new(false);
/// Ends the name of a step that holds what the engine worked out after the one before it, such as
/// a text's bounds (`serve("run")`). Undo and Redo go on past it if nothing that is saved changed.
const REST: &str = "\u{200B}";
/// Something that is saved changed since the last such step was undone or done again.
static SAVED_CHANGE: AtomicBool = AtomicBool::new(true);

fn record(f: impl FnOnce(&mut Deltas)) {
    f(&mut DELTAS.lock().unwrap());
    PENDING.store(true, Relaxed);
}

/// The id held for the instance at `idx`, without assigning one.
fn known(s: S, idx: c_int) -> Option<u64> {
    let ids = s.field(REGISTRY, c"renium.ids");
    s.dup(idx);
    unsafe { (api().rawget)(s.0, ids) };
    (s.kind(-1) == T_NUMBER).then(|| s.number(-1) as u64)
}

/// Ask about edits again after a save, a recovery copy or undoing a `REST` step.
fn needs_change() -> bool {
    DIRTY.load(Relaxed) != CHANGED
        || !SAVED_CHANGE.load(Relaxed)
        || crate::headless::no_shell()
            && (!MARKED.load(Relaxed) || !NEEDS_COPY.load(Relaxed) || !EDITED.load(Relaxed))
}

fn asks(l: L) -> bool {
    needs_change() && edit_vm(l)
}

fn need_copy() {
    // A recovery leaves Studio's unsaved mark set. The next edit won't
    // necessarily raise it again for step_edit to see.
    if !NEEDS_COPY.swap(true, Relaxed) {
        crate::plugins::early_recovery(false);
    }
}

// A plugin can return to its caller before the next step flushes HistoryState.
fn edited() {
    if !EDITED.swap(true, Relaxed) && place_open() {
        let at = std::time::UNIX_EPOCH
            .elapsed()
            .unwrap_or_default()
            .as_millis() as u64;
        send(0, renium_ipc::Message::Edited { at });
    }
}

fn mark_changed() {
    // Studio skips recovery for some edits it saves, including attributes,
    // Archivable and moves across a non-archivable parent.
    if crate::headless::no_shell()
        && let Some(mark) = mark()
    {
        mark.store(true, Relaxed);
        edited();
        need_copy();
    }
    DIRTY.store(CHANGED, Relaxed);
    SAVED_CHANGE.store(true, Relaxed);
    PENDING.store(true, Relaxed);
}

/// Script analysis writes down its rules, the view makes services to draw with,
/// and saving sets InsertionHash and temporarily moves linked package definitions.
static BY_ITSELF: OnceLock<[std::ops::Range<usize>; 4]> = OnceLock::new();

/// Studio's setter of `mark`, which passes over what those do.
unsafe extern "C-unwind" fn set_mark(game: usize, on: bool) {
    if on {
        // SAFETY: this is the live DataModel whose property just changed.
        unsafe { crate::headless::check_camera(game) };
        crate::plugins::edited();
    } else {
        crate::plugins::saved();
    }
    // SAFETY: the byte of the DataModel this setter is for.
    let mark = unsafe { AtomicBool::from_ptr((game + UNSAVED.load(Relaxed)) as *mut bool) };
    // Tags and terrain can change while Studio writes the place.
    // By the next frame the save may have cleared the only mark of that edit.
    let saving = WRITES.load(Relaxed) && DIRTY.load(Relaxed) != CHANGED;
    let report = crate::headless::no_shell() && !EDITED.load(Relaxed);
    let edit = on
        && (saving || !NEEDS_COPY.load(Relaxed) || report)
        && HOLD
            .get()
            .is_some_and(|hold| game + hold.instance == EDIT_GAME.load(Relaxed));
    if edit {
        need_copy();
    }
    let during_save = edit && saving;
    if !(during_save || edit && report) && mark.load(Relaxed) == on {
        return;
    }
    if on && let Some(own) = BY_ITSELF.get() {
        let mut at = [std::ptr::null_mut(); 16];
        // SAFETY: valid buffer.
        let n = unsafe { RtlCaptureStackBackTrace(1, 16, at.as_mut_ptr(), std::ptr::null_mut()) };
        if at[..n as usize]
            .iter()
            .any(|&p| own.iter().any(|range| range.contains(&(p as usize))))
        {
            return;
        }
    }
    if edit && report {
        if ALONE.load(Relaxed) || MARKED.load(Relaxed) || dirty() {
            edited();
        } else if place_open() && TEAM_MARKS.fetch_add(1, Relaxed) == 0 {
            // Close must keep even an edit that hasn't reached step_edit yet.
            send(0, renium_ipc::Message::TeamMark(true));
        }
    }
    if during_save {
        mark_changed();
    }
    mark.store(on, SeqCst);
}

/// Studio's own mark in the place's DataModel, for a change it saves.
fn mark() -> Option<&'static AtomicBool> {
    let (hold, at @ 1..) = (HOLD.get()?, UNSAVED.load(Relaxed)) else {
        return None;
    };
    let game = EDIT_GAME.load(Relaxed) - hold.instance;
    // SAFETY: a byte of the live DataModel, in its own step.
    Some(unsafe { AtomicBool::from_ptr((game + at) as *mut bool) })
}

type IsSaved = unsafe extern "C-unwind" fn(usize) -> bool;
static SAVED_INSTANCE: OnceLock<(IsSaved, usize)> = OnceLock::new();

fn instance_changed(inst: usize, what: &str) {
    let edit = EDIT_GAME.load(Relaxed);
    if edit != 0 && needs_change() {
        let &(saved, parent) = SAVED_INSTANCE.get().unwrap();
        let mut at = inst;
        // SAFETY: the live instance and its ancestors under the DataModel lock.
        while at != 0 && at != edit {
            at = unsafe { *((at + parent) as *const usize) };
        }
        if at == edit && unsafe { saved(inst) } {
            mark_changed();
            line(format_args!("luau: dirty: {what}"));
        }
    }
}

// A move within game doesn't fire DescendantRemoving. Check the old branch here.
// ItemChanged sees only the new branch. Detaching already fires DescendantRemoving.
static REPARENT: AtomicUsize = AtomicUsize::new(0);
#[repr(C)]
struct ParentChange {
    _old: *const usize,
    new: *const usize,
    _other: [usize; 2],
    child: usize,
}

unsafe extern "C-unwind" fn reparent(change: *const ParentChange) -> usize {
    type Move = unsafe extern "C-unwind" fn(*const ParentChange) -> usize;
    // SAFETY: prep verified the reference to the new parent and the live child.
    if unsafe { *(*change).new } != 0 {
        instance_changed(unsafe { (*change).child }, "moving child");
    }
    let original = unsafe { std::mem::transmute::<usize, Move>(REPARENT.load(Acquire)) };
    unsafe { original(change) }
}

// Attributes don't fire ItemChanged. Listen at the shared signal instead of connecting
// AttributeChanged on every instance in every place.
static ATTRIBUTE_CHANGED: AtomicUsize = AtomicUsize::new(0);
unsafe extern "C-unwind" fn attribute_changed(inst: usize, name: usize, notify: u8, kind: u32) {
    type Signal = unsafe extern "C-unwind" fn(usize, usize, u8, u32);
    // Studio restores these two attributes asynchronously on open, even on a freshly
    // saved place. If it actually converts the lighting it sets its own mark.
    // SAFETY: the signal borrows the attribute name for this call.
    let text = unsafe { members::string_bytes(name) };
    if !matches!(
        text,
        b"RBX_LightingTechnologyUnifiedMigration" | b"RBX_OriginalTechnologyOnFileLoad"
    ) {
        instance_changed(inst, "attribute");
        team_changes::attribute(inst, text);
    }
    // SAFETY: original signal with its arguments unchanged.
    let signal = unsafe { std::mem::transmute::<usize, Signal>(ATTRIBUTE_CHANGED.load(Acquire)) };
    unsafe { signal(inst, name, notify, kind) };
}

/// The camera the place was opened with, until Team Create replaced it.
static FIRST_CAMERA: AtomicUsize = AtomicUsize::new(0);

fn current_camera(s: S) -> usize {
    let camera = s.field(s.service(c"Workspace"), c"CurrentCamera");
    // SAFETY: an instance's userdata holds its `shared_ptr<Instance>`.
    unsafe { ((api().topointer)(s.0, camera) as *const usize).as_ref() }.map_or(0, |at| *at)
}

/// How many services the place had when it was opened, or when Studio's mark last changed.
static SERVICE_COUNT: AtomicI32 = AtomicI32::new(0);
/// Native marks to check at the next step, before reporting an edit.
static TEAM_MARKS: AtomicI32 = AtomicI32::new(0);

fn service_count(s: S) -> c_int {
    let all = s.method(s.global(c"game"), c"GetChildren", 1, |_| 0);
    unsafe { (api().objlen)(s.0, all) as c_int }
}

/// In Team Create Studio also marks the place for what each editor has for itself and Roblox never
/// gets: a camera once the session has begun, whose events may come a step after the mark, and a
/// service that somebody asked for first. What is changed in one counts by itself.
fn own_mark(l: L, marks: i32) -> bool {
    let mut own = false;
    let _ = run(l, |t| {
        let s = S(t);
        let now = service_count(s);
        let added = now - SERVICE_COUNT.swap(now, Relaxed);
        if !in_team(s) {
            return;
        }
        let first = FIRST_CAMERA.load(Relaxed);
        // Studio marks twice when it replaces the initial camera, once per new
        // service afterwards. Keep any extra mark, e.g. a tag or terrain edit.
        let expected = if first != 0 && current_camera(s) != first {
            FIRST_CAMERA.store(0, Relaxed);
            2
        } else {
            added
        };
        own = expected > 0 && (marks == 0 || marks == expected);
    });
    own
}

/// Studio's DataModel marks itself dirty for a change it saves (`handlers._saved`).
fn saved_change(s: S, inst: c_int, prop: Option<&str>) {
    let base = s.top();
    let handlers = s.field(REGISTRY, c"renium.lua");
    if s.kind(handlers) == T_TABLE && s.kind(s.field(handlers, c"_saved")) == T_FUNCTION {
        s.dup(inst);
        match prop {
            Some(p) => {
                s.str(p);
            }
            None => unsafe { (api().pushnil)(s.0) },
        };
        unsafe { (api().call)(s.0, 2, 1) };
        if unsafe { (api().toboolean)(s.0, -1) } != 0 {
            mark_changed();
            let class = s.field(inst, c"ClassName");
            line(format_args!(
                "luau: dirty: {}.{}",
                s.text(class).unwrap_or_default(),
                prop.unwrap_or("Parent")
            ));
        }
    }
    s.truncate(base);
}

/// Whether the instance at `inst` is the place's: not the camera, which the shell moves, nor what
/// is over the view or in plugin panels, which are watched on their own.
fn in_place(s: S, inst: c_int) -> bool {
    let under = |class| {
        let found = s.method(inst, c"FindFirstAncestorOfClass", 1, |s| {
            s.str(class);
            1
        });
        s.kind(found) != T_NIL
    };
    s.text(s.field(inst, c"ClassName")).as_deref() != Some("Camera")
        && !under("CoreGui")
        && !under("PluginGuiService")
}

unsafe extern "C-unwind" fn on_changed(l: L) -> c_int {
    let s = S(l);
    if s.kind(2) != T_STRING {
        return 0;
    }
    if asks(l)
        && let Some(name) = s.text(2)
    {
        saved_change(s, 1, Some(&name));
    }
    if !TOUCHED.load(Relaxed) && edit_vm(l) && in_place(s, 1) {
        TOUCHED.store(true, Relaxed);
        PENDING.store(true, Relaxed);
    }
    if !tracked(l) {
        return 0;
    }
    let property = bytes(s, 2);
    if matches!(property, b"Playing" | b"IsPlaying") {
        own_work::plays(s);
    }
    if crate::headless::no_shell() {
        return 0;
    }
    SCENE.store(true, Relaxed);
    let is_name = property == b"Name";
    // Moving within the DataModel changes Parent without changing its descendant set.
    // Coalesce this with DescendantAdded and resolve the final parent at flush.
    if property == b"Parent" && s.kind(s.field(1, c"Parent")) != T_NIL {
        record_addition(s);
        PAGE_GEN.fetch_add(1, Relaxed);
    }
    let id = if is_name {
        known(s, 1)
    } else {
        let watched = s.field(REGISTRY, c"renium.watched");
        s.dup(1);
        unsafe { (api().rawget)(l, watched) };
        (s.kind(-1) == T_NUMBER).then(|| s.number(-1) as u64)
    };
    if is_name
        && s.kind(s.field(REGISTRY, c"renium.searchRoots")) == T_TABLE
        && announced(s, s.field(REGISTRY, c"renium.ann"), 1).is_none()
    {
        record_addition(s);
    }
    if let Some(id) = id
        && let Some(name) = s.text(2)
    {
        record(|d| d.changed.push((id, name)));
    }
    0
}

unsafe extern "C-unwind" fn on_added(l: L) -> c_int {
    let s = S(l);
    if asks(l) {
        saved_change(s, 1, None);
    }
    if !tracked(l) {
        return 0;
    }
    SCENE.store(true, Relaxed);
    record_addition(s);
    PAGE_GEN.fetch_add(1, Relaxed);
    0
}

fn record_addition(s: S) {
    // History needs to know something arrived. Only Explorer needs the instances.
    if !crate::headless::no_shell() {
        let added = s.field(REGISTRY, c"renium.added");
        s.dup(1);
        unsafe { (api().pushboolean)(s.0, 1) };
        unsafe { (api().rawset)(s.0, added) };
    }
    ADDED.store(true, Relaxed);
    PENDING.store(true, Relaxed);
}

unsafe extern "C-unwind" fn on_removing(l: L) -> c_int {
    let s = S(l);
    if asks(l) {
        saved_change(s, 1, None);
    }
    if !tracked(l) {
        return 0;
    }
    SCENE.store(true, Relaxed);
    PAGE_GEN.fetch_add(1, Relaxed);
    if let Some(id) = known(s, 1) {
        record(|d| d.removed.push(id));
    }
    0
}

unsafe extern "C-unwind" fn on_selection(l: L) -> c_int {
    if tracked(l) {
        DRAG_ACTIVE.store(false, Relaxed);
        record(|d| d.selection = true);
    }
    0
}

/// The parent id `inst` is announced under, if any.
fn announced(s: S, ann: c_int, inst: c_int) -> Option<u64> {
    s.dup(inst);
    unsafe { (api().rawget)(s.0, ann) };
    let parent = (s.kind(-1) == T_NUMBER).then(|| s.number(-1) as u64);
    s.pop(1);
    parent
}

fn announce(s: S, ann: c_int, inst: c_int, parent: Option<u64>) {
    s.dup(inst);
    match parent {
        Some(p) => s.int(p as i64),
        None => unsafe {
            (api().pushnil)(s.0);
            s.top()
        },
    };
    unsafe { (api().rawset)(s.0, ann) };
}

fn watch_children(s: S, inst: c_int, open: c_int) {
    s.dup(inst);
    unsafe { (api().pushboolean)(s.0, 1) };
    unsafe { (api().rawset)(s.0, open) };
}

fn has_children(s: S, inst: c_int, open: c_int) -> bool {
    let child = s.method(inst, c"FindFirstChildWhichIsA", 1, |s| {
        s.str("Instance");
        1
    });
    let any = s.kind(child) != T_NIL;
    s.pop(1);
    // An empty branch is fully loaded. Its first addition must arrive without an expand.
    if !any && open != 0 {
        watch_children(s, inst, open);
    }
    any
}

/// The parent of `inst` when it is in the document under a parent the client opened.
fn open_parent_with(
    s: S,
    game: c_int,
    open: c_int,
    ids: c_int,
    objs: c_int,
    inst: c_int,
) -> Option<u64> {
    let base = s.top();
    let parent = s.field(inst, c"Parent");
    let mut out = None;
    if s.kind(parent) != T_NIL {
        s.dup(parent);
        unsafe { (api().rawget)(s.0, open) };
        if s.kind(-1) != T_NIL
            && (unsafe { (api().topointer)(s.0, parent) == (api().topointer)(s.0, game) } || {
                let r = s.method(parent, c"IsDescendantOf", 1, |s| {
                    s.dup(game);
                    1
                });
                unsafe { (api().toboolean)(s.0, r) != 0 }
            })
        {
            out = Some(id_of_with(s, ids, objs, parent));
        }
    }
    s.truncate(base);
    out
}

/// Remove `inst` and its descendants from the bridge's registry tables once detached from `game`.
fn evict_one(s: S, ids: c_int, objs: c_int, ann: c_int, open: c_int, watched: c_int, inst: c_int) {
    s.dup(inst);
    unsafe { (api().rawget)(s.0, ids) };
    let id = (s.kind(-1) == T_NUMBER).then(|| s.number(-1) as u64);
    s.pop(1);
    if let Some(id) = id {
        s.int(id as i64);
        unsafe { (api().pushnil)(s.0) };
        unsafe { (api().rawset)(s.0, objs) };
    }
    for tbl in [ids, ann, open, watched] {
        s.dup(inst);
        unsafe { (api().pushnil)(s.0) };
        unsafe { (api().rawset)(s.0, tbl) };
    }
}

fn evict_subtree(
    s: S,
    ids: c_int,
    objs: c_int,
    ann: c_int,
    open: c_int,
    watched: c_int,
    inst: c_int,
) {
    let base = s.top();
    if has_children(s, inst, 0) {
        let desc = s.method(inst, c"GetDescendants", 1, |_| 0);
        for i in 1..=unsafe { (api().objlen)(s.0, desc) } {
            unsafe { (api().rawgeti)(s.0, desc, i) };
            evict_one(s, ids, objs, ann, open, watched, s.top());
            s.pop(1);
        }
    }
    evict_one(s, ids, objs, ann, open, watched, inst);
    s.truncate(base);
}

/// Send the deltas recorded since the last flush, then `HistoryState` if it changed.
fn flush(l: L) {
    if !PENDING.swap(false, Relaxed) {
        return;
    }
    let mut d = std::mem::take(&mut *DELTAS.lock().unwrap());
    let replies = std::mem::take(&mut *REPLIES.lock().unwrap());
    let select = replies
        .iter()
        .find(|r| matches!(r.1, Reply::Selection))
        .map(|r| r.0);
    if DISCARD.swap(false, Relaxed) {
        d.changed.clear();
    }
    d.changed.sort_unstable();
    d.changed.dedup();
    d.removed.sort_unstable();
    d.removed.dedup();
    let has_added = ADDED.swap(false, Relaxed);
    let mut removed = Vec::new();
    let mut added: Vec<PackedInstance> = Vec::new();
    let mut paths = Vec::new();
    let mut added_text = String::new();
    let mut filter_changed = false;
    let mut changed = Vec::new();
    let mut last_metadata = None;
    let mut selection = Vec::new();
    let mut history = (false, false);
    let mut steps = <[String; 2]>::default();
    let r = run(l, |t| {
        let s = S(t);
        let objs = s.field(REGISTRY, c"renium.objs");
        let ids = s.field(REGISTRY, c"renium.ids");
        let ann = s.field(REGISTRY, c"renium.ann");
        let mut to_evict = Vec::new();
        if !d.removed.is_empty() || has_added {
            let game = s.global(c"game");
            let open = s.field(REGISTRY, c"renium.open");
            if !d.removed.is_empty() {
                if PAGE_CACHE.lock().unwrap().0 != 0 {
                    *PAGE_CACHE.lock().unwrap() = (0, 0);
                    unsafe { (api().pushnil)(t) };
                    s.set(REGISTRY, c"renium.page");
                }
                for &id in &d.removed {
                    let base = s.top();
                    s.int(id as i64);
                    unsafe { (api().rawget)(t, objs) };
                    if s.kind(-1) == T_NIL {
                        s.truncate(base);
                        continue;
                    }
                    let inst = s.top();
                    let detached = s.kind(s.field(inst, c"Parent")) == T_NIL;
                    if announced(s, ann, inst).is_some()
                        && (detached || open_parent_with(s, game, open, ids, objs, inst).is_none())
                    {
                        announce(s, ann, inst, None);
                        removed.push(id);
                    }
                    if detached || {
                        let in_game = s.method(inst, c"IsDescendantOf", 1, |s| {
                            s.dup(game);
                            1
                        });
                        unsafe { (api().toboolean)(t, in_game) == 0 }
                    } {
                        to_evict.push(id);
                    }
                    s.truncate(base);
                }
            }
            if has_added {
                let roots = s.field(REGISTRY, c"renium.searchRoots");
                let set = s.field(REGISTRY, c"renium.added");
                unsafe { (api().createtable)(t, 0, 0) };
                s.set(REGISTRY, c"renium.added");
                unsafe { (api().createtable)(t, 0, 0) };
                let child_idx = s.top();
                unsafe { (api().pushnil)(t) };
                while unsafe { (api().next)(t, set) } != 0 {
                    let inst = s.top() - 1;
                    let old = announced(s, ann, inst);
                    let parent = open_parent_with(s, game, open, ids, objs, inst);
                    // InstancesAdded can move a loaded subtree and keep its selection.
                    // Only remove its old row when the destination is outside the loaded tree.
                    if old.is_some() && parent.is_none() {
                        announce(s, ann, inst, None);
                        removed.push(id_of_with(s, ids, objs, inst));
                    }
                    if let Some(parent) = parent.filter(|p| Some(*p) != old) {
                        announce(s, ann, inst, Some(parent));
                        let id = id_of_with(s, ids, objs, inst);
                        let class = push_text(s, s.field(inst, c"ClassName"), &mut added_text);
                        let name = push_text(s, s.field(inst, c"Name"), &mut added_text);
                        let p = s.field(inst, c"Parent");
                        s.dup(p);
                        unsafe { (api().rawget)(t, child_idx) };
                        let pmap = if s.kind(-1) == T_TABLE {
                            s.top()
                        } else {
                            s.pop(1);
                            let kids = s.method(p, c"GetChildren", 1, |_| 0);
                            let nkids = unsafe { (api().objlen)(t, kids) };
                            unsafe { (api().createtable)(t, 0, nkids) };
                            let map = s.top();
                            for j in 1..=nkids {
                                unsafe { (api().rawgeti)(t, kids, j) };
                                s.int(j as i64 - 1);
                                unsafe { (api().rawset)(t, map) };
                            }
                            s.dup(p);
                            s.dup(map);
                            unsafe { (api().rawset)(t, child_idx) };
                            map
                        };
                        s.dup(inst);
                        unsafe { (api().rawget)(t, pmap) };
                        let index = if s.kind(-1) == T_NUMBER {
                            s.number(-1) as u32
                        } else {
                            0
                        };
                        added.push(PackedInstance {
                            has_children: has_children(s, inst, open),
                            id,
                            parent,
                            index,
                            class,
                            name,
                        });
                    } else if parent.is_none() && !filter_changed && s.kind(roots) == T_TABLE {
                        let handlers = s.field(REGISTRY, c"renium.lua");
                        s.field(handlers, c"_explorerMatch");
                        s.dup(roots);
                        s.field(REGISTRY, c"renium.filter");
                        s.dup(inst);
                        unsafe { (api().call)(t, 3, 1) };
                        filter_changed = unsafe { (api().toboolean)(t, -1) != 0 };
                    }
                    s.truncate(inst);
                }
            }
        }
        if !d.changed.is_empty() {
            let ctx = ReadCtx::new(s, ids, objs);
            let mut last_class: Option<(String, Option<Names>)> = None;
            let loop_base = s.top();
            for (id, name) in &d.changed {
                s.int(*id as i64);
                unsafe { (api().rawget)(t, objs) };
                if s.kind(-1) == T_NIL {
                    s.truncate(loop_base);
                    continue;
                }
                let inst = s.top();
                if matches!(name.as_str(), "Tags" | "Attributes" | "AttributesSerialize") {
                    if last_metadata != Some(*id) {
                        instance_metadata(s, &ctx, inst, *id);
                        last_metadata = Some(*id);
                    }
                    s.truncate(loop_base);
                    continue;
                }
                let props = if name == "Name" {
                    None
                } else {
                    let cidx = s.field(inst, c"ClassName");
                    let class = std::str::from_utf8(bytes(s, cidx)).unwrap_or("");
                    match &last_class {
                        Some((prev, cached)) if prev == class => cached.as_ref(),
                        _ => {
                            let found =
                                PROPERTY_NAMES.lock().unwrap().as_ref().and_then(|m| {
                                    m.iter().find_map(|cache| cache.get(class).cloned())
                                });
                            last_class = Some((class.to_owned(), found));
                            last_class.as_ref().and_then(|(_, c)| c.as_ref())
                        }
                    }
                };
                let listed = props.is_some_and(|n| n.contains(name));
                let ty = match (props, &last_class) {
                    (Some(_), Some((class, _))) if !listed => native_type(class, name),
                    (Some(p), _) => p.native.get(name).cloned(),
                    _ => None,
                };
                if name == "Name" || listed || ty.is_some() {
                    let v = with_cstr(name, |k| push_property(s, inst, name, k, ty.as_ref()));
                    let val = read_ctx(s, &ctx, v);
                    if name == "CFrame"
                        && let Value::CFrame(cf) = val
                        && let Some(props) = props
                    {
                        for (extra, ev) in [
                            ("Position", Value::Vector3([cf[0], cf[1], cf[2]])),
                            ("Orientation", Value::Vector3(cframe_orientation(cf))),
                        ] {
                            if props.contains(extra)
                                && d.changed
                                    .binary_search_by(|(i, n)| {
                                        i.cmp(id).then_with(|| n.as_str().cmp(extra))
                                    })
                                    .is_err()
                            {
                                changed.push((*id, extra.into(), ev));
                            }
                        }
                    }
                    // Origin is the world pivot, including the part's local offset.
                    if matches!(
                        name.as_str(),
                        "CFrame" | "PivotOffset" | "WorldPivot" | "PrimaryPart"
                    ) && props.is_some_and(|p| p.contains("Origin"))
                        && INSPECTED.lock().unwrap().0.binary_search(id).is_ok()
                    {
                        let pivot = s.method(inst, c"GetPivot", 1, |_| 0);
                        changed.push((*id, "Origin".into(), Value::CFrame(read_cframe(s, pivot))));
                    }
                    // The original and the Server Authority item share a value but
                    // have independent descriptors. Either can be the one that changed.
                    if name != "Name"
                        && let Some((class, Some(names))) = &last_class
                        && class == "Workspace"
                    {
                        let peer = name
                            .strip_suffix("Alias")
                            .map_or_else(|| format!("{name}Alias"), str::to_owned);
                        if names.contains(&peer) {
                            changed.push((*id, peer, read_ctx(s, &ctx, v)));
                        }
                    }
                    changed.push((*id, name.clone(), val));
                    if last_metadata != Some(*id) && props.is_some() && name != "Name" && {
                        let handlers = s.field(REGISTRY, c"renium.lua");
                        let check = s.field(handlers, c"_modified");
                        s.dup(inst);
                        s.str(name);
                        unsafe { (api().call)(s.0, 2, 1) };
                        unsafe { (api().toboolean)(s.0, check) != 0 }
                    } {
                        instance_metadata(s, &ctx, inst, *id);
                        last_metadata = Some(*id);
                    }
                }
                s.truncate(loop_base);
            }
            // Where an instance is decides none of its rows, and changes most.
            let touched = {
                let inspected = INSPECTED.lock().unwrap();
                (d.changed.iter()).any(|(id, name)| {
                    !matches!(name.as_str(), "CFrame" | "Position" | "Orientation")
                        && inspected.0.binary_search(id).is_ok()
                })
            };
            if touched {
                send_hidden(s, objs, None);
            }
            let inspected = INSPECTED.lock().unwrap().0.clone();
            let shown = (changed.iter()).filter(|(id, ..)| inspected.binary_search(id).is_ok());
            pack_references(s, shown.map(|c| &c.2), &mut paths, &mut added_text);
        }
        if d.selection || select.is_some() {
            let sel = s.service(c"Selection");
            let list = s.method(sel, c"Get", 1, |_| 0);
            unsafe { (api().createtable)(t, 0, 0) };
            let watched = s.top();
            for i in 1..=unsafe { (api().objlen)(t, list) } {
                unsafe { (api().rawgeti)(t, list, i) };
                let inst = s.top();
                let id = id_of_with(s, ids, objs, inst);
                selection.push(id);
                s.dup(inst);
                s.int(id as i64);
                unsafe { (api().rawset)(t, watched) };
                s.pop(1);
            }
            s.dup(watched);
            s.set(REGISTRY, c"renium.watched");
        }
        if !to_evict.is_empty() {
            let game = s.global(c"game");
            let open = s.field(REGISTRY, c"renium.open");
            let watched = s.field(REGISTRY, c"renium.watched");
            for id in to_evict {
                let base = s.top();
                s.int(id as i64);
                unsafe { (api().rawget)(t, objs) };
                if s.kind(-1) != T_NIL {
                    let inst = s.top();
                    if s.kind(s.field(inst, c"Parent")) == T_NIL || {
                        let in_game = s.method(inst, c"IsDescendantOf", 1, |s| {
                            s.dup(game);
                            1
                        });
                        unsafe { (api().toboolean)(t, in_game) == 0 }
                    } {
                        evict_subtree(s, ids, objs, ann, open, watched, inst);
                    }
                }
                s.truncate(base);
            }
        }
        let chs = s.service(c"ChangeHistoryService");
        // The services and settings that a place starts with belong to no undo step: undoing the
        // first change, also a plugin's or the engine's own, would take them back too.
        if has_added && edit_vm(t) && DIRTY.load(Relaxed) == CLEAN {
            reset_unrecorded(s, chs);
        }
        let u = s.method(chs, c"GetCanUndo", 2, |_| 0);
        let r = s.method(chs, c"GetCanRedo", 2, |_| 0);
        history = unsafe {
            (
                (api().toboolean)(t, u - 1) != 0,
                (api().toboolean)(t, r - 1) != 0,
            )
        };
        steps = [u, r].map(|i| s.text(i).unwrap_or_default().replace(REST, ""));
        // The services that Studio and its plugins create while a place opens are no step to undo.
        if DIRTY.load(Relaxed) == CLEAN && FIRST_RECORDING.load(Relaxed) {
            reset_first_recording(s, chs);
            FIRST_RECORDING.store(true, Relaxed);
        }
    });
    if let Err(e) = r {
        line(format_args!("luau: flush failed: {e}"));
        for (request, ..) in replies {
            fail(request, &e);
        }
        return;
    }
    // Voxel edits (including their undo/redo) have no instance/property deltas.
    let implicit_change = |(_, reply, _): &&(u64, Reply, bool)| {
        matches!(
            reply,
            Reply::Committed
                | Reply::Unrecorded { .. }
                | Reply::Service(
                    crate::service::Out::Committed | crate::service::Out::TerrainChanged
                )
        )
    };
    if last_metadata.is_some()
        || replies.iter().any(|r| implicit_change(&r))
        || !(removed.is_empty() && added.is_empty() && changed.is_empty())
    {
        REVISION.fetch_add(1, Relaxed);
    }
    // Studio's own edits mark the place dirty whatever they touch.
    if replies.iter().filter(implicit_change).any(|r| r.2) {
        DIRTY.store(CHANGED, Relaxed);
    }
    if !removed.is_empty() {
        send(
            0,
            renium_ipc::Message::InstancesRemoved(renium_ipc::Batch::Borrowed(&removed)),
        );
    }
    if filter_changed && added.is_empty() {
        send(0, renium_ipc::Message::ExplorerFilterChanged);
    }
    if !added.is_empty() {
        let wire: Vec<renium_ipc::Instance<'_>> =
            added.iter().map(|i| i.wire(&added_text)).collect();
        send(
            0,
            renium_ipc::Message::InstancesAdded(renium_ipc::Batch::Borrowed(&wire)),
        );
    }
    send_paths(0, &paths, &added_text);
    if !changed.is_empty() {
        let wire: Vec<renium_ipc::Property<'_>> = changed
            .iter()
            .map(|(id, name, v)| renium_ipc::Property {
                id: *id,
                name,
                value: v.wire(),
            })
            .collect();
        send(
            0,
            renium_ipc::Message::PropertiesChanged(renium_ipc::Batch::Borrowed(&wire)),
        );
    }
    if d.selection || select.is_some() {
        line(format_args!("luau: selection {selection:?}"));
        send(
            select.unwrap_or(0),
            renium_ipc::Message::SelectionChanged(renium_ipc::Batch::Borrowed(&selection)),
        );
    }
    let mut last = STEPS.lock().unwrap();
    if *last != steps {
        line(format_args!("luau: history steps {steps:?}"));
        send(0, renium_ipc::Message::HistorySteps(&steps[0], &steps[1]));
        *last = steps;
    }
    drop(last);
    send_history(Some(history));
    // The shell asks for the pictures of its own drags.
    if TOUCHED.swap(false, Relaxed) && !DRAG_ACTIVE.load(Relaxed) {
        crate::frame::widget_changed("");
    }
    for (request, reply, _) in replies {
        match reply {
            Reply::Committed | Reply::Acknowledged => {
                send(request, renium_ipc::Message::TransactionCommitted)
            }
            Reply::Command(result) => send(request, renium_ipc::Message::CommandResult(&result)),
            Reply::Unrecorded { property, typed } => {
                if typed || changed.iter().any(|(_, name, _)| *name == property) {
                    send(0, renium_ipc::Message::NotUndoable(&property));
                }
                send(request, renium_ipc::Message::TransactionCommitted)
            }
            Reply::Service(out) => crate::service::send(request, &out),
            Reply::Rest(next) if !SAVED_CHANGE.swap(true, Relaxed) => submit(request, next),
            Reply::Rest(_) => send(request, renium_ipc::Message::TransactionCommitted),
            Reply::Selection => {}
        }
    }
}

/// Send `HistoryState` when it differs from the last one sent; `None` keeps undo and redo.
fn send_history(undo_redo: Option<(bool, bool)>) {
    let mut last = HISTORY.lock().unwrap();
    let (can_undo, can_redo) = undo_redo.or(last.map(|h| (h.0, h.1))).unwrap_or_default();
    let state = (can_undo, can_redo, DIRTY.load(Relaxed) != CLEAN);
    if *last != Some(state) {
        *last = Some(state);
        send(
            0,
            renium_ipc::Message::HistoryState {
                can_undo,
                can_redo,
                dirty: state.2,
            },
        );
    }
}

/// The place has changes to save.
pub fn dirty() -> bool {
    DIRTY.load(Relaxed) != CLEAN
}

/// The engine is asked to save, and then copies the place: a change from here on may miss the file.
pub fn saving() {
    WRITES.store(true, Relaxed);
    let _ = DIRTY.compare_exchange(CHANGED, SAVING, Relaxed, Relaxed);
}

/// We asked for the place to go to Roblox, and Studio has not said yet that it is there. A plugin's own
/// publish ends without a word to us.
static PUBLISHING: AtomicBool = AtomicBool::new(false);
/// To another place than the open one, whose changes stay unsaved then.
static ELSEWHERE: AtomicBool = AtomicBool::new(false);
/// The same until Studio has decided what is open after it.
static STAYS: AtomicBool = AtomicBool::new(false);

pub fn publishing(elsewhere: bool) {
    PUBLISHING.store(true, Relaxed);
    ELSEWHERE.store(elsewhere, Relaxed);
    STAYS.store(elsewhere, Relaxed);
    saving();
}

/// Does the open place stay what it is, though it has just gone to another one? Asked once.
pub fn stays() -> bool {
    STAYS.swap(false, Relaxed)
}

/// Studio copies the place for Roblox now.
pub fn uploading() {
    if PUBLISHING.load(Relaxed) {
        saving();
    }
}

/// The save ended. Written to `path`, the document lives there.
pub fn saved(path: Option<&str>) {
    if let Some(path) = path {
        *PATH.lock().unwrap() = Some(path.to_owned());
        MARKED.store(false, Relaxed);
    }
    save_ended(path.is_some());
}

/// Saved, to a file or to Roblox, the document is clean but for what changed meanwhile.
pub fn save_ended(done: bool) {
    let to = if done { CLEAN } else { CHANGED };
    let _ = DIRTY.compare_exchange(SAVING, to, Relaxed, Relaxed);
    WRITES.store(false, Relaxed);
    if done && dirty() {
        submit(
            0,
            Job::Lua {
                name: "changedMeanwhile",
                args: String::new(),
                raw: Raw(Vec::new()),
            },
        );
    }
    send_history(None);
}

pub fn publish_ended(success: bool) {
    PUBLISHING.store(false, Relaxed);
    if ELSEWHERE.swap(false, Relaxed) {
        let _ = DIRTY.compare_exchange(SAVING, CHANGED, Relaxed, Relaxed);
    }
    save_ended(success);
}

/// Saved to Roblox, or not. The engine has its hands on the place a moment longer and would refuse
/// the next save, so the shell hears of it after that.
pub fn uploaded(
    request: u64,
    failure: renium_ipc::PublishFailure,
    universe_id: u64,
    mut message: String,
) {
    let success = failure == renium_ipc::PublishFailure::None;
    if !success && message.is_empty() && crate::net::hold::upload_cut() {
        message = "the connection broke, and it may have arrived all the same".into();
    }
    publish_ended(success);
    let _ = crate::qt::on_main(move || {
        crate::qt::once_enabled("savePlaceToRobloxAction", move || {
            line(format_args!("publish: {failure:?} {message:?}"));
            send(
                request,
                renium_ipc::Message::PublishFinished {
                    success,
                    universe_id,
                    failure,
                    message: &message,
                },
            );
        });
    });
}

// ---------------------------------------------------------------------------------------
// Instance ids.

/// The id of the instance at `idx` using hoisted `renium.ids` and `renium.objs` tables.
fn id_of_with(s: S, ids: c_int, objs: c_int, idx: c_int) -> u64 {
    s.dup(idx);
    unsafe { (api().rawget)(s.0, ids) };
    let id = if s.kind(-1) == T_NUMBER {
        s.number(-1) as u64
    } else {
        let id = NEXT_ID.fetch_add(1, Relaxed);
        s.dup(idx);
        s.int(id as i64);
        unsafe { (api().rawset)(s.0, ids) };
        s.int(id as i64);
        s.dup(idx);
        unsafe { (api().rawset)(s.0, objs) };
        id
    };
    s.pop(1);
    id
}

/// The id of the instance at `idx`, assigning one on first sight.
fn id_of(s: S, idx: c_int) -> u64 {
    let base = s.top();
    let ids = s.field(REGISTRY, c"renium.ids");
    let objs = s.field(REGISTRY, c"renium.objs");
    let id = id_of_with(s, ids, objs, idx);
    s.truncate(base);
    id
}

/// A query for what is selected or shown can arrive after the next flush evicts its target:
/// `gone` is then no error.
fn lookup_instance(s: S, objs: c_int, id: u64, gone: bool) -> Option<c_int> {
    s.int(id as i64);
    unsafe { (api().rawget)(s.0, objs) };
    if s.kind(-1) == T_NIL {
        s.pop(1);
        if !gone || !(1..NEXT_ID.load(Relaxed)).contains(&id) {
            raise(s, &format!("unknown instance id {id}"));
        }
        return None;
    }
    Some(s.top())
}

fn instance_with(s: S, objs: c_int, id: u64) -> c_int {
    lookup_instance(s, objs, id, false).unwrap()
}

fn parent_locked(s: S, inst: c_int) -> bool {
    let lock = PARENT_LOCK.load(Relaxed);
    lock != 0
        && unsafe { *(*((api().topointer)(s.0, inst) as *const *const u8)).add(lock) & 1 != 0 }
}

/// Raise a Luau error with `message` from inside `run`.
fn raise(s: S, message: &str) -> ! {
    s.global(c"error");
    s.str(message);
    unsafe { (api().call)(s.0, 1, 0) };
    unreachable!("error() returned")
}

// ---------------------------------------------------------------------------------------
// Values.

struct ReadCtx {
    ids: c_int,
    objs: c_int,
    typeof_fn: c_int,
    tostring_fn: c_int,
}

impl ReadCtx {
    fn new(s: S, ids: c_int, objs: c_int) -> Self {
        Self {
            ids,
            objs,
            typeof_fn: s.global(c"typeof"),
            tostring_fn: s.global(c"tostring"),
        }
    }
}

fn read_vec3(s: S, idx: c_int, axes: [&CStr; 3]) -> [f32; 3] {
    axes.map(|axis| {
        let x = s.number(s.field(idx, axis)) as f32;
        s.pop(1);
        x
    })
}

fn read_cframe(s: S, idx: c_int) -> [f32; 12] {
    let base = s.top();
    s.method(idx, c"GetComponents", 12, |_| 0);
    let frame = std::array::from_fn(|i| s.number(base + 1 + i as c_int) as f32);
    s.truncate(base);
    frame
}

fn read_ctx(s: S, ctx: &ReadCtx, idx: c_int) -> Value {
    match s.kind(idx) {
        T_NIL => Value::Nil,
        T_BOOLEAN => Value::Bool(unsafe { (api().toboolean)(s.0, idx) } != 0),
        T_NUMBER => {
            let n = s.number(idx);
            if n.fract() == 0.0 && n.abs() < 9.0e15 {
                Value::Integer(n as i64)
            } else {
                Value::Number(n)
            }
        }
        T_VECTOR => Value::Vector3(read_vec3(s, idx, [c"X", c"Y", c"Z"])),
        T_STRING => Value::Text(s.text(idx).unwrap_or_default()),
        _ => {
            let base = s.top();
            s.dup(ctx.typeof_fn);
            s.dup(idx);
            unsafe { (api().call)(s.0, 1, 1) };
            let out = match bytes(s, base + 1) {
                b"Instance" => Value::Ref(id_of_with(s, ctx.ids, ctx.objs, idx)),
                b"Vector3" => Value::Vector3(read_vec3(s, idx, [c"X", c"Y", c"Z"])),
                b"Color3" => Value::Color3(read_vec3(s, idx, [c"R", c"G", c"B"])),
                b"EnumItem" => {
                    let f = s.dup(ctx.tostring_fn);
                    s.field(idx, c"EnumType");
                    unsafe { (api().call)(s.0, 1, 1) };
                    let enum_type = s.text(f).unwrap_or_default();
                    let name = s.text(s.field(idx, c"Name")).unwrap_or_default();
                    Value::Enum { enum_type, name }
                }
                b"UDim2" => {
                    let x = s.field(idx, c"X");
                    let xs = s.number(s.field(x, c"Scale")) as f32;
                    let xo = s.number(s.field(x, c"Offset")) as f32;
                    let y = s.field(idx, c"Y");
                    let ys = s.number(s.field(y, c"Scale")) as f32;
                    let yo = s.number(s.field(y, c"Offset")) as f32;
                    Value::UDim2([xs, xo, ys, yo])
                }
                b"CFrame" => Value::CFrame(read_cframe(s, idx)),
                b"Vector2"
                | b"BrickColor"
                | b"UDim"
                | b"Rect"
                | b"NumberRange"
                | b"NumberSequence"
                | b"ColorSequence"
                | b"Font"
                | b"Faces"
                | b"SecurityCapabilities"
                | b"PhysicalProperties"
                | b"Content" => {
                    let handlers = s.field(REGISTRY, c"renium.lua");
                    let f = s.field(handlers, c"_formatProperty");
                    s.dup(base + 1);
                    s.dup(idx);
                    unsafe { (api().call)(s.0, 2, 1) };
                    Value::Typed {
                        kind: s.text(base + 1).unwrap_or_default(),
                        text: s.text(f).unwrap_or_default(),
                    }
                }
                _ => {
                    let f = s.dup(ctx.tostring_fn);
                    s.dup(idx);
                    unsafe { (api().call)(s.0, 1, 1) };
                    Value::Text(s.text(f).unwrap_or_default())
                }
            };
            s.truncate(base);
            out
        }
    }
}

fn push_with(s: S, objs: c_int, v: &Value) -> c_int {
    match v {
        Value::Nil => unsafe { (api().pushnil)(s.0) },
        Value::Bool(b) => unsafe { (api().pushboolean)(s.0, *b as c_int) },
        Value::Integer(i) => {
            s.int(*i);
        }
        Value::Number(n) => {
            s.num(*n);
        }
        Value::Text(t) => {
            s.str(t);
        }
        Value::Bytes(b) => unsafe { (api().pushlstring)(s.0, b.as_ptr() as _, b.len()) },
        Value::Vector3(v) => {
            s.call_global(c"Vector3", c"new", 1, |s| {
                v.iter().for_each(|&x| {
                    s.num(f64::from(x));
                });
                3
            });
        }
        Value::CFrame(c) => {
            s.call_global(c"CFrame", c"new", 1, |s| {
                c.iter().for_each(|&x| {
                    s.num(f64::from(x));
                });
                12
            });
        }
        Value::Ref(id) => {
            instance_with(s, objs, *id);
        }
        Value::Color3(c) => {
            s.call_global(c"Color3", c"new", 1, |s| {
                c.iter().for_each(|&x| {
                    s.num(f64::from(x));
                });
                3
            });
        }
        Value::Enum { enum_type, name } => {
            let enums = s.global(c"Enum");
            let ty = with_cstr(enum_type, |k| s.field(enums, k));
            with_cstr(name, |k| s.field(ty, k));
        }
        Value::UDim2(u) => {
            s.call_global(c"UDim2", c"new", 1, |s| {
                u.iter().for_each(|&x| {
                    s.num(f64::from(x));
                });
                4
            });
        }
        Value::Typed { kind, text } => {
            let handlers = s.field(REGISTRY, c"renium.lua");
            s.field(handlers, c"_parseProperty");
            s.str(kind);
            s.str(text);
            unsafe { (api().call)(s.0, 2, 1) };
        }
    }
    s.top()
}

// ---------------------------------------------------------------------------------------
// Commands.

// InsertObject's IncrementNamesSetting uses the first free decimal suffix.
// Check inside the transaction, even if the shell has only one page of siblings.
fn insertion_name(s: S, parent: c_int, class: &str) -> String {
    let children = s.method(parent, c"GetChildren", 1, |_| 0);
    let mut taken = std::collections::HashSet::new();
    for i in 1..=unsafe { (api().objlen)(s.0, children) } {
        unsafe { (api().rawgeti)(s.0, children, i) };
        if let Some(name) = s.text(s.field(s.top(), c"Name"))
            && let Some(suffix) = name.strip_prefix(class)
        {
            if suffix.is_empty() {
                taken.insert(0);
            } else if let Ok(n) = suffix.parse::<usize>() {
                taken.insert(n);
            }
        }
        s.truncate(children);
    }
    s.pop(1);
    let n = (0..=taken.len()).find(|n| !taken.contains(n)).unwrap();
    if n == 0 {
        class.to_owned()
    } else {
        format!("{class}{n}")
    }
}

fn new_object(s: S, inst: c_int) {
    unsafe extern "C" fn nothing() {}
    let dm = EDIT_DM.load(Acquire);
    let Some(defaults) = NEW_OBJECT.get().filter(|_| dm != 0) else {
        return;
    };
    // SAFETY: the userdata of a live Instance is its shared_ptr. The call takes over the one
    // reference added here. The DataModel is Edit's, whose lock this thread holds.
    unsafe {
        let object = *((api().topointer)(s.0, inst) as *const [usize; 2]);
        std::sync::atomic::AtomicU32::from_ptr((object[1] + 8) as *mut u32).fetch_add(1, Relaxed);
        defaults(&object, dm, &&[nothing as _; 8]);
    }
}

fn push_instances(s: S, objs: c_int, ids: &[u64]) -> c_int {
    unsafe { (api().createtable)(s.0, ids.len() as c_int, 0) };
    let list = s.top();
    for (i, &id) in ids.iter().enumerate() {
        s.int(i as i64 + 1);
        instance_with(s, objs, id);
        unsafe { (api().rawset)(s.0, list) };
    }
    1
}

fn set_selection(s: S, objs: c_int, ids: &[u64]) {
    let sel = s.service(c"Selection");
    s.method(sel, c"Set", 0, |s| push_instances(s, objs, ids));
}

// A disclosure request reads one page. A hierarchy request walks unopened branches
// iteratively, so depth does not consume VM stack and both use the same live subscriptions.
fn children(l: L, request: u64, mut parents: Vec<u64>, cursor: Option<u64>, path: Option<u64>) {
    let mut items = Vec::new();
    let mut text = String::new();
    let mut next = None;
    let result = run(l, |t| {
        let s = S(t);
        let objs = s.field(REGISTRY, c"renium.objs");
        let ids = s.field(REGISTRY, c"renium.ids");
        let open = s.field(REGISTRY, c"renium.open");
        let ann = s.field(REGISTRY, c"renium.ann");
        let epoch = PAGE_GEN.load(Relaxed);
        if let Some(mut id) = path {
            let root = id_of_with(s, ids, objs, s.global(c"game"));
            s.truncate(ann);
            while id != root {
                let Some(inst) = lookup_instance(s, objs, id, true) else {
                    break;
                };
                let parent = s.field(inst, c"Parent");
                if s.kind(parent) == T_NIL {
                    break;
                }
                id = id_of_with(s, ids, objs, parent);
                s.truncate(ann);
                if id != root {
                    parents.push(id);
                }
            }
        }
        while let Some(parent) = parents.pop() {
            let Some(p) = lookup_instance(s, objs, parent, true) else {
                continue;
            };
            watch_children(s, p, open);
            if cursor == Some(0) || path.is_some() {
                let handlers = s.field(REGISTRY, c"renium.lua");
                if s.kind(handlers) == T_TABLE
                    && s.kind(s.field(handlers, c"_trackExplorer")) == T_FUNCTION
                {
                    s.dup(p);
                    unsafe { (api().call)(t, 1, 0) };
                }
                s.truncate(p);
            }
            let start = cursor.unwrap_or_default() as usize;
            let list = if start > 0 && *PAGE_CACHE.lock().unwrap() == (parent, epoch) {
                s.field(REGISTRY, c"renium.page")
            } else {
                s.method(p, c"GetChildren", 1, |_| 0)
            };
            let total = unsafe { (api().objlen)(t, list) } as usize;
            let mut end = total;
            if cursor.is_some() {
                end = total.min(start.saturating_add(PAGE));
                if end < total {
                    next = Some(end as u64);
                    s.dup(list);
                    s.set(REGISTRY, c"renium.page");
                    *PAGE_CACHE.lock().unwrap() = (parent, epoch);
                } else if PAGE_CACHE.lock().unwrap().0 != 0 {
                    *PAGE_CACHE.lock().unwrap() = (0, 0);
                    unsafe { (api().pushnil)(t) };
                    s.set(REGISTRY, c"renium.page");
                }
            }
            let count = end.saturating_sub(start);
            items.reserve(count);
            text.reserve(count * 24);
            for i in start..end {
                unsafe { (api().rawgeti)(t, list, i as c_int + 1) };
                let child = s.top();
                let id = id_of_with(s, ids, objs, child);
                announce(s, ann, child, Some(parent));
                let has_children = has_children(s, child, open);
                if has_children && cursor.is_none() && path.is_none() {
                    parents.push(id);
                }
                items.push(PackedInstance {
                    id,
                    parent,
                    index: i as u32,
                    has_children,
                    class: push_text(s, s.field(child, c"ClassName"), &mut text),
                    name: push_text(s, s.field(child, c"Name"), &mut text),
                });
                s.truncate(list);
            }
            s.truncate(ann);
        }
    });
    if let Err(e) = result {
        return fail(request, &e);
    }
    // Even an empty branch needs a final response.
    let mut remaining = items.as_slice();
    loop {
        let (page, rest) = remaining.split_at(PAGE.min(remaining.len()));
        let wire: Vec<_> = page.iter().map(|i| i.wire(&text)).collect();
        let items = wire.as_slice().into();
        send(
            request,
            if cursor.is_some() {
                renium_ipc::Message::Children { items, next }
            } else {
                renium_ipc::Message::HierarchyPage {
                    items,
                    last: rest.is_empty(),
                }
            },
        );
        if rest.is_empty() {
            break;
        }
        remaining = rest;
    }
}

mod viewport;

fn execute(l: L, request: u64, job: Job) {
    if !matches!(&job, Job::StartPageFind(..) | Job::Inbox(_)) {
        // Registry names and typed search text stay out of the job trace.
        line(format_args!("luau: request {request} {job:?}"));
    }
    match job {
        Job::Close(kept) => {
            if let Err(e) = crate::qt::on_main(move || close_now(request, kept)) {
                fail(request, &e);
            }
        }
        Job::DeactivatePlugin(id) => plugin_mouse(Some(&id)),
        Job::RestoreQuality => {
            if let Err(e) = run(l, |t| {
                let s = S(t);
                if s.kind(s.field(REGISTRY, c"renium.restoreQuality")) == T_FUNCTION {
                    unsafe { (api().call)(t, 0, 0) };
                }
            }) {
                line(format_args!("luau: restoring graphics: {e}"));
            }
        }
        Job::Inbox(command) => inbox::execute(l, command),
        Job::StartPage => start_page::query(l, request),
        Job::StartPageFind(term, names) => start_page::find(l, request, &term, names),
        Job::ActivityLink(event, key) => activity_feed::link(l, request, event, &key),
        Job::ActivityWatch(universe, open) => activity_feed::watch(l, universe, open),
        Job::PublishAs(target) => {
            publishing(false);
            publish_place::upload(l, request, target)
        }
        Job::Emulate(op) => emulation::execute(l, request, op),
        Job::TeamCreate(action) => team_create::execute(l, request, action),
        Job::Template(universe, place) => start_page::open(l, request, universe, place),
        Job::Tutorial(method) => start_page::tutorial(l, request, method),
        Job::HardReload(generation) => hot_module::hard_reload(l, generation),
        Job::Restart(_, guid, source) => reload::restart(l, &guid, &source),
        Job::TourPlay => {
            if let Err(e) = run(l, |t| {
                let s = S(t);
                let a = api();
                unsafe { (a.pushcclosurek)(t, compile, c"renium".as_ptr(), 0, std::ptr::null()) };
                s.str(include_str!("tour_play.luau"));
                s.str("=renium");
                unsafe { (a.call)(t, 2, 1) };
                unsafe { (a.pushcclosurek)(t, lua_event, c"renium".as_ptr(), 0, std::ptr::null()) };
                unsafe { (a.call)(t, 1, 0) };
            }) {
                line(format_args!("luau: tour play {e}"));
            }
        }
        Job::Looks(user) => {
            if let Err(e) = run(l, |t| {
                let s = S(t);
                // The characters that are getting theirs just now.
                if s.kind(s.field(REGISTRY, c"renium.looks")) == T_NIL {
                    unsafe { (api().createtable)(t, 0, 0) };
                    s.set(REGISTRY, c"renium.looks");
                }
                compiled(s, include_str!("looks.luau"));
                s.num(user as f64);
                s.field(REGISTRY, c"renium.looks");
                unsafe { (api().call)(t, 2, 0) };
            }) {
                line(format_args!("luau: looks {e}"));
            }
        }
        Job::Hierarchy(roots) => children(l, request, roots, None, None),
        Job::ExplorerPath(id) => children(l, request, Vec::new(), None, Some(id)),
        Job::InsertRecommendations(parent, classes) => {
            insert_recommendations(l, request, parent, &classes)
        }
        Job::ObjectMembers(class) => object_members(l, request, &class),
        Job::DropExplorerSelection(parent) => explorer_edit(l, request, parent, None),
        Job::RenameExplorerInstance(id, name) => explorer_edit(l, request, id, Some(&name)),
        Job::StopExplorerFilter => {
            if let Err(e) = run(l, |t| {
                unsafe { (api().pushnil)(t) };
                S(t).set(REGISTRY, c"renium.searchRoots");
            }) {
                fail(request, &e);
            }
        }
        Job::ExplorerFilter(query, roots, search) => {
            // createGuestSearching.fetchNextResultsWithBudget yields between whole pages.
            // Keep the ExplorerFilter cursor on this VM until the shell asks to continue.
            const PAGE_SIZE: usize = 100;
            let budget = std::time::Duration::from_millis(search.guest_ms);
            let mut next = None;
            let mut matches = Vec::new();
            let mut paths = Vec::new();
            let mut text = String::new();
            let result = run(l, |t| {
                let s = S(t);
                let ids = s.field(REGISTRY, c"renium.ids");
                let objs = s.field(REGISTRY, c"renium.objs");
                let open = s.field(REGISTRY, c"renium.open");
                let ann = s.field(REGISTRY, c"renium.ann");
                let mut filter = s.field(REGISTRY, c"renium.filter");
                if s.kind(filter) == T_NIL {
                    s.pop(1);
                    filter = s.call_global(c"Instance", c"new", 1, |s| {
                        s.str("ExplorerFilter");
                        1
                    });
                    s.global(c"game");
                    s.set(filter, c"Parent");
                    s.dup(filter);
                    s.set(REGISTRY, c"renium.filter");
                }
                if search.resume.is_none() {
                    unsafe { (api().createtable)(t, 0, roots.len() as c_int) };
                    let visible = s.top();
                    for &root in &roots {
                        instance_with(s, objs, root);
                        unsafe {
                            (api().pushboolean)(t, 1);
                            (api().rawset)(t, visible);
                        }
                    }
                    s.set(REGISTRY, c"renium.searchRoots");
                    s.method(filter, c"SetFilter", 0, |s| {
                        s.str(&query);
                        1
                    });
                }
                let first = search.resume.unwrap_or_default();
                let started = std::time::Instant::now();
                let mut fetched = false;
                for (i, &root) in roots.iter().enumerate().skip(first) {
                    if search.resume != Some(i) {
                        s.method(filter, c"BeginSearch", 0, |s| {
                            instance_with(s, objs, root);
                            1
                        });
                    }
                    // SearchBar gets local completions. createGuestSearching.startSearchAsync
                    // supplies the rest from the active DataModel after starting the first root.
                    if i == 0 && search.resume.is_none() {
                        let ac = s.method(filter, c"GetAutocompleter", 1, |_| 0);
                        let range = s.field(ac, c"ReplaceRange");
                        let start = s.number(s.field(range, c"X")) as usize;
                        let external = s.field(ac, c"RequiresOutsideContext");
                        let external = unsafe { (api().toboolean)(t, external) } != 0;
                        let list = s.method(ac, c"GetSuggestions", 1, |_| 0);
                        let mut values = Vec::new();
                        for i in 1..=unsafe { (api().objlen)(t, list) } {
                            unsafe { (api().rawgeti)(t, list, i) };
                            if let Some(value) = s.text(s.top()) {
                                values.push(value);
                            }
                            s.pop(1);
                        }
                        line(format_args!(
                            "Explorer suggestions {} at {start}",
                            values.len()
                        ));
                        send(
                            request,
                            renium_ipc::Message::ExplorerSuggestions {
                                start,
                                values,
                                external,
                            },
                        );
                        s.truncate(filter);
                    }
                    loop {
                        let more = s.method(filter, c"HasMoreResults", 1, |_| 0);
                        let has_more = unsafe { (api().toboolean)(t, more) != 0 };
                        s.pop(1);
                        if !has_more {
                            break;
                        }
                        let cost = matches.len() as f64 * search.cost_per_result
                            + paths.len() as f64 * search.cost_per_datum;
                        if matches.len() >= renium_ipc::MAX_PAYLOAD / 16 - PAGE_SIZE
                            || (fetched || i != first)
                                && (started.elapsed() >= budget || cost >= search.budget)
                        {
                            next = Some(i);
                            return;
                        }
                        fetched = true;
                        let page = s.method(filter, c"GetSearchResults", 1, |s| {
                            s.int(PAGE_SIZE as i64);
                            1
                        });
                        for i in 1..=unsafe { (api().objlen)(t, page) } {
                            unsafe { (api().rawgeti)(t, page, i as c_int) };
                            matches.push(id_of_with(s, ids, objs, s.top()));
                            pack_path(s, [ids, objs, ann, open], &mut paths, &mut text);
                            s.truncate(page);
                        }
                        s.pop(1);
                    }
                }
            });
            // As in receiveSearchResults, install the ancestry even if the query
            // has changed. Later queries reuse these announced instances.
            send_paths(request, &paths, &text);
            match result {
                Ok(()) => {
                    line(format_args!(
                        "luau: request {request} Explorer matches {}",
                        matches.len()
                    ));
                    let total = search.previous + matches.len();
                    let mut count = None;
                    if next.is_none() && total > 1 {
                        // Keep formatting separate: a missing translator must not lose results.
                        let _ = run(l, |t| {
                            let s = S(t);
                            let handlers = s.field(REGISTRY, c"renium.lua");
                            let result = s.field(handlers, c"_explorerCount");
                            s.int(total as i64);
                            unsafe { (api().call)(t, 1, 1) };
                            count = s.text(result);
                        });
                    }
                    let progress = match next {
                        Some(root) => renium_ipc::ExplorerProgress::More(root),
                        None => renium_ipc::ExplorerProgress::Done(
                            count.unwrap_or_else(|| total.to_string()),
                        ),
                    };
                    send(
                        request,
                        renium_ipc::Message::ExplorerMatches {
                            ids: matches.as_slice().into(),
                            progress,
                        },
                    );
                }
                Err(e) => fail(request, &e),
            }
        }
        Job::Children { parent, cursor } => children(l, request, vec![parent], Some(cursor), None),
        Job::Properties {
            id,
            cursor,
            inspect,
        } => {
            let mut has_audio_curves = false;
            let mut resolved: Option<Names> = None;
            let mut fallback_class: Option<String> = None;
            let mut values = Vec::new();
            let batch = run(l, |t| {
                let s = S(t);
                let objs = s.field(REGISTRY, c"renium.objs");
                let ids = s.field(REGISTRY, c"renium.ids");
                let Some(inst) = lookup_instance(s, objs, id, inspect) else {
                    resolved = Some(Arc::new(ClassProps::new(Vec::new())));
                    return;
                };
                let watched = s.field(REGISTRY, c"renium.watched");
                s.dup(inst);
                unsafe { (api().rawget)(t, watched) };
                if s.kind(-1) == T_NIL {
                    s.pop(1);
                    s.dup(inst);
                    s.int(id as i64);
                    unsafe { (api().rawset)(t, watched) };
                } else {
                    s.pop(1);
                }
                let class_idx = s.field(inst, c"ClassName");
                let class = std::str::from_utf8(bytes(s, class_idx)).unwrap_or("");
                has_audio_curves = matches!(class, "AudioEmitter" | "AudioListener");
                let Some(names) = class_props(s, inst, class, inspect) else {
                    fallback_class = Some(class.to_owned());
                    return;
                };
                let start = (cursor as usize).min(names.list.len());
                let end = names.list.len().min(start + PAGE);
                resolved = Some(names.clone());
                values.reserve(end - start);
                let ctx = ReadCtx::new(s, ids, objs);
                if inspect && cursor == 0 {
                    send_hidden(s, objs, Some(&[id]));
                    instance_metadata(s, &ctx, inst, id);
                }
                read_props(s, &ctx, inst, id, &names, start..end, &mut values);
            });
            let names = if let Some(class) = fallback_class {
                let names = match readable_properties_fallback(l, id, &class, inspect) {
                    Ok(n) => n,
                    Err(e) => return fail(request, &e),
                };
                let start = (cursor as usize).min(names.list.len());
                let end = names.list.len().min(start + PAGE);
                values.reserve(end - start);
                let retry = run(l, |t| {
                    let s = S(t);
                    let objs = s.field(REGISTRY, c"renium.objs");
                    let ctx = ReadCtx::new(s, s.field(REGISTRY, c"renium.ids"), objs);
                    read_props(
                        s,
                        &ctx,
                        instance_with(s, objs, id),
                        id,
                        &names,
                        start..end,
                        &mut values,
                    );
                });
                if retry.is_err() {
                    values.clear();
                    read_properties_individually(l, id, &names, start, end, &mut values);
                }
                names
            } else {
                match (batch, resolved) {
                    (Err(e), None) => return fail(request, &e),
                    (Ok(()), None) => return fail(request, "properties probe did not resolve"),
                    (Ok(()), Some(names)) => names,
                    (Err(_), Some(names)) => {
                        let start = (cursor as usize).min(names.list.len());
                        let end = names.list.len().min(start + PAGE);
                        values.clear();
                        read_properties_individually(l, id, &names, start, end, &mut values);
                        names
                    }
                }
            };
            let end = names
                .list
                .len()
                .min((cursor as usize).min(names.list.len()) + PAGE);
            let next = (end < names.list.len()).then_some(end as u64);
            let audio = (has_audio_curves && cursor == 0).then_some(std::slice::from_ref(&id));
            if inspect {
                send_references(l, values.iter().map(|v| &v.2));
            }
            send_properties(
                request,
                next,
                [(names.as_ref(), values.as_slice(), audio.unwrap_or(&[]))],
            );
        }
        Job::RigMappings(query) => adaptive_animation::query(l, request, &query),
        Job::ReadAnimationClip(id, error) => animation_clip::read(l, request, id, &error),
        Job::InspectSelection(ids, watch) => inspect_selection(l, request, &ids, watch),
        Job::Transaction {
            label,
            edits,
            drag,
            phase,
        } => {
            cancel_drag(l);
            transaction(l, request, &label, &edits, drag, phase);
        }
        Job::Undo | Job::Redo => {
            let held = DRAG_ACTIVE.swap(false, Relaxed);
            if held {
                call_drag(l, c"_dragHold");
            }
            let undo = matches!(job, Job::Undo);
            let mut reply = Reply::Acknowledged;
            let r = run(l, |t| {
                let s = S(t);
                let chs = s.service(c"ChangeHistoryService");
                // Script text replacements do not create engine waypoints.
                let can = s.method(
                    chs,
                    if undo { c"GetCanUndo" } else { c"GetCanRedo" },
                    2,
                    |_| 0,
                );
                if unsafe { (api().toboolean)(t, can - 1) } == 0 {
                    return;
                }
                let rest = s.text(can).is_some_and(|name| name.ends_with(REST));
                SAVED_CHANGE.store(!rest, Relaxed);
                s.method(chs, if undo { c"Undo" } else { c"Redo" }, 0, |_| 0);
                s.field(s.field(REGISTRY, c"renium.lua"), c"_deselectHash");
                unsafe { (api().call)(t, 0, 0) };
                reply = match rest {
                    true => Reply::Rest(if undo { Job::Undo } else { Job::Redo }),
                    false => Reply::Committed,
                };
                // ItemChanged doesn't report all tag/attribute operations on undo.
                if PROPERTY_NAMES
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_none_or(|m| m[1].is_empty())
                {
                    return;
                }
                let selection = s.service(c"Selection");
                let list = s.method(selection, c"Get", 1, |_| 0);
                for i in 1..=unsafe { (api().objlen)(t, list) } {
                    unsafe { (api().rawgeti)(t, list, i) };
                    let inst = s.top();
                    if let Some(id) = known(s, inst) {
                        record(|d| d.changed.push((id, "Attributes".into())));
                    }
                    s.truncate(list);
                }
            });
            if held {
                call_drag(l, c"_dragResume");
            }
            match r {
                Ok(()) => answer_after_flush(l, request, reply),
                Err(e) => fail(request, &e),
            }
        }
        Job::Abandon(steps) => crate::worker::abandon(steps),
        Job::Server(clients) => {
            let headless = crate::headless::no_shell();
            if headless && !crate::worker::take_server(request) {
                return;
            }
            cancel_drag(l);
            // Studio's own server and clients test: `ExecuteMultiplayerTestAsync` launches
            // the server with `clients` players on startup and yields until the test ends,
            // so it runs as its own task. Its return is the only sign that Studio has put the
            // test before away (0x286cb20): until then it would take the new test's arguments
            // with it, whose absence ends the engine (0x286c250). It also returns where Studio
            // could not write the server's place, see `server_saved`.
            let r = run(l, |t| {
                let s = S(t);
                let test = s.service(c"StudioTestService");
                s.field(s.global(c"task"), c"spawn");
                compiled(
                    s,
                    "local tests, clients, before, over, epoch, mine = ...\n\
                     while before and coroutine.status(before) ~= 'dead' do task.wait() end\n\
                     mine()\n\
                     local ok, why = pcall(tests.ExecuteMultiplayerTestAsync, tests, clients, {})\n\
                     over(epoch)\n\
                     if not ok then error(why, 0) end",
                );
                s.dup(test);
                s.num(renium_ipc::initial_players(clients) as f64);
                s.field(REGISTRY, c"renium.test");
                let over = c"renium".as_ptr();
                unsafe { (api().pushcclosurek)(t, test_over, over, 0, std::ptr::null()) };
                s.num(crate::worker::test_epoch() as f64);
                unsafe { (api().pushcclosurek)(t, own_test, over, 0, std::ptr::null()) };
                unsafe { (api().call)(t, 7, 1) };
                s.set(REGISTRY, c"renium.test");
            });
            match r {
                Ok(()) if headless => {} // Already starting while waiting for recovery.
                Ok(()) => {
                    set_play(request, renium_ipc::PlayState::Starting);
                }
                Err(e) if headless => crate::worker::server_failed(&e),
                Err(e) => fail(request, &e),
            }
        }
        Job::Collections(contains, action) => collections::sample(l, request, &contains, &action),
        Job::PickMaterial(material) => {
            material_picker::watch(l, &material);
            execute(
                l,
                request,
                Job::Lua {
                    name: "material",
                    args: serde_json::json!({"Apply": material}).to_string(),
                    raw: Raw(Vec::new()),
                },
            );
        }
        Job::TextureViewer(action) => texture_viewer::handle(l, request, action),
        Job::InstanceCount => {
            if let Err(e) = run(l, |t| {
                let s = S(t);
                let count = s.number(s.field(s.service(c"Stats"), c"InstanceCount")) as u32;
                send(
                    request,
                    renium_ipc::Message::CommandResult(count.to_string().as_bytes()),
                );
            }) {
                fail(request, &e);
            }
        }
        Job::PlayInput { events, panel } => {
            if !panel.is_empty() && collects_edit() {
                PANEL_INPUT.store(true, Relaxed);
            }
            SERVING.lock().unwrap().insert(request, global_of(l));
            let r = run(l, |t| {
                let s = S(t);
                compiled(
                    s,
                    concat!(include_str!("json.luau"), "\n", include_str!("input.luau")),
                );
                let a = api();
                unsafe { (a.pushcclosurek)(t, lua_send, c"renium".as_ptr(), 0, std::ptr::null()) };
                s.num(request as f64);
                s.str(&events);
                s.str(&panel);
                unsafe {
                    (a.pushcclosurek)(t, lua_gui_id, c"renium".as_ptr(), 0, std::ptr::null());
                    let args = if crate::headless::no_shell() {
                        (a.pushnil)(t);
                        (a.pushcclosurek)(t, lua_drag_input, c"drag".as_ptr(), 0, std::ptr::null());
                        (a.pushcclosurek)(
                            t,
                            lua_window_input,
                            c"window".as_ptr(),
                            0,
                            std::ptr::null(),
                        );
                        (a.pushcclosurek)(
                            t,
                            lua_touch_clock,
                            c"clock".as_ptr(),
                            0,
                            std::ptr::null(),
                        );
                        (a.pushcclosurek)(t, lua_pose, c"pose".as_ptr(), 0, std::ptr::null());
                        (a.pushcclosurek)(t, lua_studio, c"studio".as_ptr(), 0, std::ptr::null());
                        11
                    } else {
                        5
                    };
                    (a.call)(t, args, 0);
                }
            });
            if let Err(e) = r {
                SERVING.lock().unwrap().remove(&request);
                fail(request, &e);
            }
        }
        Job::FocusTexture(meshes, uri) => texture_generator::focus(l, request, &meshes, &uri),
        Job::Lua { name, args, raw } => {
            // The shell sends watch as a single-key command (field map or false).
            if name == "avatarSettings"
                && let Some(value) = args.strip_prefix(r#"{"watch":"#)
            {
                avatar_save::watch(l, value.starts_with('{'));
            }
            if name == "publish" {
                let to = serde_json::from_str::<serde_json::Value>(&args)
                    .ok()
                    .and_then(|args| args["place_id"].as_u64());
                let open = PLACE_ID.load(Relaxed);
                publishing(
                    crate::headless::no_shell()
                        && (document_path().is_some() || open != 0 && to != Some(open)),
                );
            }
            if request != 0 {
                SERVING.lock().unwrap().insert(request, global_of(l));
            }
            let key = match name {
                "inspect" | "step" => c"renium.debugger",
                "tour" => c"renium.tour",
                _ => c"renium.lua",
            };
            let r = run(l, |t| {
                let s = S(t);
                let handlers = s.field(REGISTRY, key);
                if s.kind(handlers) != T_TABLE {
                    raise(s, "backend services are not loaded");
                }
                with_cstr(name, |k| s.field(handlers, k));
                s.num(request as f64);
                s.str(&args);
                unsafe { (api().pushlstring)(t, raw.0.as_ptr() as _, raw.0.len()) };
                unsafe { (api().call)(t, 3, 0) };
            });
            // What still fails behind the answer, as behind a command that took too long, is not one.
            if let Err(e) = r
                && (SERVING.lock().unwrap().remove(&request).is_some() || request == 0)
            {
                fail(request, &e);
            }
        }
        Job::Pick {
            x,
            y,
            width,
            height,
            mode,
            tutorial,
        } => {
            if let Some(phase) = tutorial
                && tutorial_links::consume(l, request, [x, y], [width, height], phase)
            {
                return;
            }
            let (mut id, mut hit, mut ancestors) = (None, None, Vec::new());
            let mut class = None;
            let mut gizmo = None;
            let mut cycle = None;
            let mut constraint = constraint_tool::Update::default();
            let r = run(l, |t| {
                let s = S(t);
                let func = s.field(s.field(REGISTRY, c"renium.lua"), c"_pick");
                s.num(f64::from(x));
                s.num(f64::from(y));
                s.num(f64::from(width));
                s.num(f64::from(height));
                s.num(match mode {
                    renium_ipc::PickMode::Hit => 0.,
                    renium_ipc::PickMode::Select => 1.,
                    renium_ipc::PickMode::Cycle { advance } => 2. + f64::from(!advance),
                    renium_ipc::PickMode::SubPart => 4.,
                    renium_ipc::PickMode::Hover(alt) => alt.map_or(7., |alt| 5. + f64::from(alt)),
                    renium_ipc::PickMode::ScaleHandle { alt, hover } => match (hover, alt) {
                        (true, _) => 5. + f64::from(alt),
                        (false, true) => 3.,
                        (false, false) => 1.,
                    },
                    renium_ipc::PickMode::Paint(_) => 8.,
                    renium_ipc::PickMode::Transform { alt, shift } => {
                        10. + f64::from(alt) + 3. * f64::from(shift)
                    }
                    renium_ipc::PickMode::Workplane => 12.,
                    renium_ipc::PickMode::Face => 15.,
                    renium_ipc::PickMode::Constraint(input) => {
                        use renium_ipc::ConstraintInput::*;
                        match input {
                            Hover | Press => 9.,
                            Leave | Close => 7.,
                        }
                    }
                });
                let advance = matches!(mode, renium_ipc::PickMode::Cycle { advance: true });
                let align = matches!(mode, renium_ipc::PickMode::Transform { shift: true, .. });
                let near_scale = matches!(mode, renium_ipc::PickMode::ScaleHandle { .. });
                unsafe {
                    (api().pushboolean)(t, near_scale as c_int);
                    (api().call)(t, 6, if advance { 9 } else { 4 + c_int::from(align) });
                }
                if align && s.kind(func + 4) != T_NIL {
                    gizmo = Some(renium_ipc::PickGizmo::Align(read_cframe(s, func + 4)));
                }
                if near_scale && s.kind(func) == T_BOOLEAN {
                    gizmo = Some(renium_ipc::PickGizmo::ScaleHandle);
                    return;
                }
                if mode == renium_ipc::PickMode::Workplane {
                    if s.kind(func) != T_NIL {
                        let xyz = [c"X", c"Y", c"Z"];
                        gizmo = Some(renium_ipc::PickGizmo::Workplane {
                            frame: read_cframe(s, s.field(func, c"CFrame")),
                            size: read_vec3(s, s.field(func, c"Size"), xyz),
                            origin: read_vec3(s, func + 1, xyz),
                            direction: read_vec3(s, func + 2, xyz),
                        });
                    }
                    return;
                }
                if let renium_ipc::PickMode::Constraint(input) = mode {
                    constraint.pointer(s, input, func);
                    return;
                }
                if s.kind(func) != T_NIL {
                    id = Some(id_of(s, func));
                    hit = Some([1, 2, 3].map(|i| s.number(func + i) as f32));
                    if mode == renium_ipc::PickMode::Hit {
                        class = s.text(s.field(func, c"ClassName"));
                    }
                    if advance {
                        cycle = Some(renium_ipc::SelectionCycle {
                            eye: read_vec3(s, func + 4, [c"X", c"Y", c"Z"]),
                            cursor: [5, 6].map(|i| s.number(func + i) as f32),
                            viewport: [7, 8].map(|i| s.number(func + i) as f32),
                        });
                    }
                    if matches!(
                        mode,
                        renium_ipc::PickMode::Select
                            | renium_ipc::PickMode::Cycle { advance: false }
                    ) && !avatar::is_a(s, func, "PVInstance")
                    {
                        use renium_ipc::PickGizmo;
                        if avatar::is_a(s, func, "Attachment") {
                            gizmo = Some(PickGizmo::Attachment);
                        } else if ["Constraint", "WeldConstraint", "NoCollisionConstraint"]
                            .iter()
                            .any(|class| avatar::is_a(s, func, class))
                        {
                            gizmo = Some(PickGizmo::Constraint);
                        }
                    }
                    // createGuestHoverTracker sends the hovered instance's ancestors so the
                    // host can mark the deepest visible one.
                    if matches!(
                        mode,
                        renium_ipc::PickMode::Hover(Some(_))
                            | renium_ipc::PickMode::ScaleHandle { hover: true, .. }
                    ) {
                        let (ids, objs) = (
                            s.field(REGISTRY, c"renium.ids"),
                            s.field(REGISTRY, c"renium.objs"),
                        );
                        let base = s.top();
                        let mut at = func;
                        while s.kind(s.field(at, c"Parent")) != T_NIL {
                            let up = id_of_with(s, ids, objs, s.top());
                            ancestors.push(up);
                            s.truncate(base);
                            at = instance_with(s, objs, up);
                        }
                    }
                }
            });
            if matches!(mode, renium_ipc::PickMode::Constraint(_)) {
                return constraint.finish(l, request, r);
            }
            match r {
                Ok(()) if let renium_ipc::PickMode::Paint(number) = mode => {
                    let Some(id) = id else {
                        return answer_after_flush(l, request, Reply::Acknowledged);
                    };
                    let edit = Edit::Set {
                        id,
                        name: "BrickColor".into(),
                        value: Value::Typed {
                            kind: "BrickColor".into(),
                            text: number.to_string(),
                        },
                    };
                    transaction(l, request, "ColorFill", &[edit], true, None);
                }
                Ok(()) => send(
                    request,
                    renium_ipc::Message::Picked {
                        id,
                        class,
                        hit,
                        gizmo,
                        cycle,
                        ancestors: ancestors.into(),
                    },
                ),
                Err(e) => fail(request, &e),
            }
        }
        Job::Weld(class) => constraint_tool::open(l, request, class),
        Job::DragSelect(step) => drag_selection::live(l, request, step),
        Job::BoxSelect {
            origin,
            planes,
            extend,
            alt,
        } => drag_selection::select(l, request, origin, planes, extend, alt),
        Job::Select(ids_in) => {
            let r = run(l, |t| {
                let s = S(t);
                let objs = s.field(REGISTRY, c"renium.objs");
                set_selection(s, objs, &ids_in);
            });
            match r {
                Ok(()) => answer_after_flush(l, request, Reply::Selection),
                Err(e) => fail(request, &e),
            }
        }
        Job::SelectPrinted(number) => match run(l, |t| log::select(S(t), number)) {
            Ok(()) => answer_after_flush(l, request, Reply::Selection),
            Err(e) => fail(request, &e),
        },
        Job::DeselectAudio(targets) => match viewport::deselect_audio(l, &targets) {
            Ok(()) => answer_after_flush(l, request, Reply::Selection),
            Err(e) => fail(request, &e),
        },
        Job::FrameAudioSources => match viewport::frame_audio(l) {
            Ok(()) => execute(l, request, Job::QueryCamera),
            Err(e) => fail(request, &e),
        },
        Job::ToggleProjection => match viewport::toggle_projection(l) {
            Ok(()) => execute(l, request, Job::QueryCamera),
            Err(e) => fail(request, &e),
        },
        Job::QueryAudioWheel(wheel) => match viewport::scrollable_at(l, wheel.at) {
            Ok(gui) => send(request, renium_ipc::Message::AudioWheel(wheel, gui)),
            Err(e) => fail(request, &e),
        },
        Job::QueryViewport { audio, inactive } => {
            send(
                request,
                renium_ipc::Message::ViewportInfo(Box::new(viewport::read(l, audio, inactive))),
            );
        }
        Job::QueryCamera => {
            let (mut transform, mut fov, mut speeds) =
                ([0f32; 12], 0f32, [0f32; CAMERA_SETTINGS.len()]);
            let mut navigation = renium_ipc::Navigation::default();
            let mut zoom_to_mouse = false;
            let mut dragger = renium_ipc::DraggerSettings::default();
            let r = run(l, |t| {
                let s = S(t);
                let objs = s.field(REGISTRY, c"renium.objs");
                let ids = s.field(REGISTRY, c"renium.ids");
                let ctx = ReadCtx::new(s, ids, objs);
                let cam = s.field(s.global(c"workspace"), c"CurrentCamera");
                if let Value::CFrame(c) = read_ctx(s, &ctx, s.field(cam, c"CFrame")) {
                    transform = c;
                }
                fov = s.number(s.field(cam, c"FieldOfView")) as f32;
                navigation.ortho_height = viewport::ortho_height(s, cam);
                let focus = s.field(cam, c"Focus");
                let point = read_vec3(s, s.field(focus, c"Position"), [c"X", c"Y", c"Z"]);
                navigation.focus_position = point;
                navigation.focus_distance = point
                    .into_iter()
                    .zip(transform)
                    .map(|(a, b)| (a - b).powi(2))
                    .sum::<f32>()
                    .sqrt();
                s.pop(2);
                // The engine's first step turns a Fixed camera to its focus, which no signal
                // tells: a place without a saved camera opens looking past it.
                if s.text(s.field(s.field(cam, c"CameraType"), c"Name"))
                    .as_deref()
                    == Some("Fixed")
                {
                    aim(&mut transform, point);
                }
                s.truncate(cam);
                let settings = s.global(c"settings");
                unsafe { (api().call)(t, 0, 1) };
                let studio = s.field(settings, c"Studio");
                for (v, name) in speeds.iter_mut().zip(CAMERA_SETTINGS) {
                    *v = s.number(s.field(studio, name)) as f32;
                    s.pop(1);
                }
                let flag = |name| {
                    let value = unsafe { (api().toboolean)(t, s.field(studio, name)) } != 0;
                    s.pop(1);
                    value
                };
                zoom_to_mouse = flag(c"Camera Zoom to Mouse Position");
                navigation.logarithmic_zoom = flag(c"CameraLogarithmicZoom");
                navigation.zoom_step = s.number(s.field(studio, c"CameraZoomStep")) as f32;
                s.pop(1);
                navigation.orbit_speed = speeds[4];
                navigation.mouse_multiplier = speeds[5];
                navigation.shift_factor = speeds[6];
                navigation.rotate_shift_factor = speeds[7];
                navigation.focus_fill_percent = speeds[8];
                navigation.alt_rotate = flag(c"CameraAltLeftMouseToRotate");
                navigation.locked = flag(c"CameraNavigationModelLocked");
                let model = s.field(studio, c"CameraNavigationModel");
                navigation.industry =
                    s.text(s.field(model, c"Name")).as_deref() == Some("IndustryCompatible");
                s.pop(2);
                let lock = s.field(studio, c"CameraRotateCursorLock");
                navigation.cursor_lock = match s.text(s.field(lock, c"Name")).as_deref() {
                    Some("FpsOnly") => renium_ipc::CursorLock::FpsOnly,
                    Some("BothModes") => renium_ipc::CursorLock::BothModes,
                    _ => renium_ipc::CursorLock::Never,
                };
                s.pop(2);
                if navigation.industry {
                    let service = s.service(c"StudioCameraService");
                    navigation.focus_distance = s.number(s.field(service, c"GraspDistance")) as f32;
                    s.truncate(studio);
                }
                // DraggerFramework reads these through StudioDraggerContext.
                let color = |name| {
                    let rgb = read_vec3(s, s.field(studio, name), [c"R", c"G", c"B"]);
                    s.pop(1);
                    rgb
                };
                dragger.axes =
                    [c"XAxisColor", c"YAxisColor", c"ZAxisColor", c"VAxisColor"].map(color);
                dragger.negative_axes = flag(c"DraggerShowNegativeAxes");
                dragger.planes = flag(c"DraggerShowPlanes");
                dragger.trackball = flag(c"DraggerShowTrackball");
                dragger.bounding_box = flag(c"Use Bounding Box Move Handles");
                dragger.show_while_dragging = flag(c"DraggerShowWhileDragging");
                dragger.show_measurement = flag(c"DraggerShowMeasurement");
                // Lua-defined: DefineFastFlag answers the effective value, as the plugin's does.
                let pickable = s.method(s.global(c"game"), c"DefineFastFlag", 1, |s| {
                    s.str("DraggerHandlePickability");
                    unsafe { (api().pushboolean)(s.0, 0) };
                    2
                });
                dragger.pickable = unsafe { (api().toboolean)(t, pickable) } != 0;
                dragger.scale = s.number(s.field(studio, c"DraggerScaleFactor")) as f32;
                let feature = |name| {
                    let value = s.method(s.global(c"game"), c"GetEngineFeature", 1, |s| {
                        s.str(name);
                        1
                    });
                    unsafe { (api().toboolean)(t, value) != 0 }
                };
                dragger.next_gen = feature("NextGenDraggersEnabledFeature");
                dragger.mark = color(if dragger.next_gen {
                    c"DraggerPassiveColor"
                } else {
                    c"Select Color"
                });
                navigation.new_controls = feature("NewCameraControls");
                if play_role(l) == Some(renium_ipc::PlayRole::Server) {
                    let separate = feature("NewCameraControls_StudioCameraUI");
                    if separate || navigation.new_controls {
                        emulation::camera_ui::watch_service(s, separate);
                    }
                }
            });
            match r {
                Ok(()) => send(
                    request,
                    renium_ipc::Message::CameraState(renium_ipc::CameraState {
                        navigation,
                        transform,
                        vertical_fov: fov,
                        speed: speeds[0],
                        shift_speed: speeds[1],
                        pan_speed: speeds[2],
                        wheel_speed: speeds[3],
                        zoom_to_mouse,
                        dragger,
                    }),
                ),
                Err(e) => fail(request, &e),
            }
        }
        Job::Bounds(ids_in) => {
            let mut boxes = Vec::new();
            let mut members = Vec::new();
            let r = run(l, |t| {
                let s = S(t);
                let objs = s.field(REGISTRY, c"renium.objs");
                let ids = s.field(REGISTRY, c"renium.ids");
                let ctx = ReadCtx::new(s, ids, objs);
                let base = s.top();
                for id in &ids_in {
                    let Some(inst) = lookup_instance(s, objs, *id, true) else {
                        continue;
                    };
                    let is = |class: &str| avatar::is_a(s, inst, class);
                    let model = is("Model");
                    let (cf, size) = if model {
                        let b = s.top();
                        s.method(inst, c"GetBoundingBox", 2, |_| 0);
                        (b + 1, b + 2)
                    } else if is("BasePart") {
                        (s.field(inst, c"CFrame"), s.field(inst, c"Size"))
                    } else if is("Attachment") {
                        // SelectionInfo uses WorldCFrame for an attachment-only
                        // basis. It contributes a point and has no PVInstance pivot.
                        let pivot = read_cframe(s, s.field(inst, c"WorldCFrame"));
                        boxes.push((pivot, [0.; 3]));
                        members.push(renium_ipc::SelectionMember {
                            id: *id,
                            cframe: pivot,
                            size: [0.; 3],
                            pivot,
                            model_scale: None,
                            uniform_scale: false,
                            part_span: [0.; 2],
                            single_truss: false,
                            primary: None,
                            pivot_editable: false,
                        });
                        s.truncate(base);
                        continue;
                    } else {
                        s.truncate(base);
                        continue;
                    };
                    if let (Value::CFrame(c), Value::Vector3(v)) =
                        (read_ctx(s, &ctx, cf), read_ctx(s, &ctx, size))
                    {
                        let Value::CFrame(pivot) =
                            read_ctx(s, &ctx, s.method(inst, c"GetPivot", 1, |_| 0))
                        else {
                            s.truncate(base);
                            continue;
                        };
                        let model_scale =
                            model.then(|| s.number(s.method(inst, c"GetScale", 1, |_| 0)) as f32);
                        boxes.push((c, v));
                        let primary = if model {
                            let part = s.field(inst, c"PrimaryPart");
                            if s.kind(part) == T_NIL {
                                None
                            } else if let Value::CFrame(frame) =
                                read_ctx(s, &ctx, s.field(part, c"CFrame"))
                            {
                                Some((id_of_with(s, ids, objs, part), frame))
                            } else {
                                None
                            }
                        } else {
                            Some((*id, c))
                        };
                        let (part_span, single_truss, multiple) =
                            part_dimensions(s, inst, (!model).then_some(v));
                        members.push(renium_ipc::SelectionMember {
                            id: *id,
                            cframe: c,
                            size: v,
                            pivot,
                            model_scale,
                            pivot_editable: ids_in.len() == 1 && {
                                s.field(s.field(REGISTRY, c"renium.lua"), c"_pivotStatus");
                                s.dup(inst);
                                unsafe { (api().call)(t, 1, 1) };
                                s.kind(-1) == T_NIL
                            },
                            part_span,
                            single_truss,
                            uniform_scale: model
                                || multiple
                                || (is("Part")
                                    && bytes(s, s.field(s.field(inst, c"Shape"), c"Name"))
                                        == b"Ball"),
                            primary,
                        });
                    }
                    s.truncate(base);
                }
            });
            match (r, bounds(&boxes)) {
                (Ok(()), Some((cframe, size))) => send(
                    request,
                    renium_ipc::Message::SelectionBounds {
                        cframe,
                        size,
                        members: members.as_slice().into(),
                    },
                ),
                (Ok(()), None) => send(request, renium_ipc::Message::NoSelectionBounds),
                (Err(e), _) => fail(request, &e),
            }
        }
        Job::Search { query, limit } => {
            let needle = query.to_ascii_lowercase();
            let mut found: Vec<PackedInstance> = Vec::new();
            let mut text_buf = String::new();
            let r = run(l, |t| {
                let s = S(t);
                let ids = s.field(REGISTRY, c"renium.ids");
                let objs = s.field(REGISTRY, c"renium.objs");
                let handlers = s.field(REGISTRY, c"renium.lua");
                if s.kind(handlers) == T_TABLE {
                    let func = s.field(handlers, c"_search");
                    if s.kind(func) == T_FUNCTION {
                        s.str(&needle);
                        s.int(i64::from(limit));
                        unsafe { (api().call)(t, 2, 6) };
                        let count = s.number(func).max(0.0) as usize;
                        if count > 0 {
                            let insts = func + 1;
                            let parents = func + 2;
                            let indices = func + 3;
                            let classes = func + 4;
                            let names = func + 5;
                            let base = s.top();
                            found.reserve(count);
                            text_buf.reserve(count * 24);
                            for i in 1..=(count as c_int) {
                                unsafe { (api().rawgeti)(t, insts, i) };
                                let id = id_of_with(s, ids, objs, base + 1);
                                unsafe { (api().rawgeti)(t, parents, i) };
                                let pid = if s.kind(base + 2) != T_NIL {
                                    id_of_with(s, ids, objs, base + 2)
                                } else {
                                    0
                                };
                                unsafe { (api().rawgeti)(t, indices, i) };
                                let index = s.number(base + 3) as u32;
                                unsafe { (api().rawgeti)(t, classes, i) };
                                let class = push_text(s, base + 4, &mut text_buf);
                                unsafe { (api().rawgeti)(t, names, i) };
                                let name = push_text(s, base + 5, &mut text_buf);
                                found.push(PackedInstance {
                                    has_children: has_children(s, base + 1, 0),
                                    id,
                                    parent: pid,
                                    index,
                                    class,
                                    name,
                                });
                                s.truncate(base);
                            }
                        }
                        return;
                    }
                }
                let needle_bytes = needle.as_bytes();
                let all = s.method(s.global(c"game"), c"GetDescendants", 1, |_| 0);
                let n = unsafe { (api().objlen)(t, all) };
                for i in 1..=n {
                    if found.len() >= limit as usize {
                        break;
                    }
                    unsafe { (api().rawgeti)(t, all, i) };
                    let inst = s.top();
                    let hit = [c"Name", c"ClassName"]
                        .iter()
                        .any(|f| contains(bytes(s, s.field(inst, f)), needle_bytes));
                    if hit {
                        let parent = s.field(inst, c"Parent");
                        let pid = id_of_with(s, ids, objs, parent);
                        let list = s.method(parent, c"GetChildren", 1, |_| 0);
                        let index = s.call_global(c"table", c"find", 1, |s| {
                            s.dup(list);
                            s.dup(inst);
                            2
                        });
                        let index = (s.number(index) as u32).saturating_sub(1);
                        let class = push_text(s, s.field(inst, c"ClassName"), &mut text_buf);
                        let name = push_text(s, s.field(inst, c"Name"), &mut text_buf);
                        found.push(PackedInstance {
                            has_children: has_children(s, inst, 0),
                            id: id_of_with(s, ids, objs, inst),
                            parent: pid,
                            index,
                            class,
                            name,
                        });
                    }
                    s.truncate(all);
                }
            });
            let wire: Vec<renium_ipc::Instance<'_>> =
                found.iter().map(|i| i.wire(&text_buf)).collect();
            match r {
                Ok(()) => send(
                    request,
                    renium_ipc::Message::SearchResults(renium_ipc::Batch::Borrowed(&wire)),
                ),
                Err(e) => fail(request, &e),
            }
        }
        Job::AutoSetup(input) => avatar_setup::handle(l, request, input.as_deref()),
        Job::AvatarViewport(view) => avatar_setup::viewport(l, request, view.as_deref()),
        Job::AvatarSave(items, batch) => avatar_setup::publish::open(l, request, &items, batch),
        Job::AvatarValidation(id, force) => {
            avatar_setup::validation::validate(l, request, id, force)
        }
        Job::PlaceAvatarPreviews(spacing) => avatar_preview::place(l, request, spacing),
        Job::PlaceSecurity(place, op) => place_security::execute(l, request, place, op),
        Job::ExportAccessories(action) => accessory_export::handle(l, request, action),
        Job::DynamicHead(action) => dynamic_head::handle(l, request, action),
        Job::CageMesh(action) => cage_migration::handle(l, request, action),
        Job::FitAccessory(action) => fitting::handle(l, request, action),
        Job::TestAvatarSetup(avatar) => avatar_test::handle(l, request, avatar),
        Job::ImportAvatar(action) => avatar_importer::handle(l, request, action),
        // A Client/Server toggle may have overtaken the queued server turn.
        Job::Camera { .. } if !edit_vm(l) && play_role(l) == Some(renium_ipc::PlayRole::Client) => {
        }
        Job::Camera {
            transform,
            fov,
            focus,
        } => {
            let r = run(l, |t| {
                let s = S(t);
                let objs = s.field(REGISTRY, c"renium.objs");
                let ws = s.global(c"workspace");
                let cam = s.field(ws, c"CurrentCamera");
                // The engine turns a Fixed camera to its Focus, so the two come together.
                // CameraType stays: plugins read it and the place is saved with it.
                push_with(s, objs, &Value::CFrame(transform));
                s.set(cam, c"CFrame");
                s.call_global(c"CFrame", c"new", 1, |s| {
                    for x in focus {
                        s.num(f64::from(x));
                    }
                    3
                });
                s.set(cam, c"Focus");
                s.num(f64::from(fov));
                s.set(cam, c"FieldOfView");
                if edit_vm(t) {
                    s.field(s.field(REGISTRY, c"renium.lua"), c"_cameraApplied");
                    s.dup(cam);
                    unsafe { (api().call)(t, 1, 0) };
                }
            });
            if let Err(e) = r {
                fail(request, &e);
            }
        }
        Job::Drag { label, op } => {
            use renium_ipc::DragOp;
            let is_end = matches!(op, DragOp::End { .. });
            DRAG_ACTIVE.store(!is_end, Relaxed);
            let mut committed = false;
            let r = run(l, |t| {
                let s = S(t);
                let handlers = s.field(REGISTRY, c"renium.lua");
                if s.kind(handlers) != T_TABLE {
                    raise(s, "backend services are not loaded");
                }
                match op {
                    DragOp::Begin {
                        physical,
                        collisions,
                        bounds,
                    } => {
                        s.field(handlers, c"_dragBegin");
                        s.str(&label);
                        for flag in [physical, collisions] {
                            unsafe { (api().pushboolean)(t, flag as c_int) };
                        }
                        let count = if let Some((frame, size)) = bounds {
                            push_f32s(s, &size);
                            push_f32s(s, &frame);
                            18
                        } else {
                            3
                        };
                        unsafe { (api().call)(t, count, 0) };
                    }
                    DragOp::Move(v) => {
                        s.field(handlers, c"_dragMove");
                        push_f32s(s, &v);
                        unsafe { (api().call)(t, 3, 0) };
                    }
                    DragOp::Transform(cf) => {
                        s.field(handlers, c"_dragTransform");
                        push_f32s(s, &cf);
                        unsafe { (api().call)(t, 12, 0) };
                    }
                    DragOp::Scale {
                        anchor,
                        basis,
                        scale,
                        uniform,
                    } => {
                        s.field(handlers, c"_dragScale");
                        push_f32s(s, &anchor);
                        for row in basis {
                            push_f32s(s, &row);
                        }
                        push_f32s(s, &scale);
                        unsafe { (api().pushboolean)(t, uniform as c_int) };
                        unsafe { (api().call)(t, 16, 0) };
                    }
                    DragOp::Workplane {
                        frame,
                        delta,
                        grid,
                        align,
                    } => {
                        let transform = align.map(|cf| (s.global(c"CFrame"), cf));
                        s.field(handlers, c"_dragWorkplane");
                        push_f32s(s, &delta);
                        s.num(f64::from(grid));
                        if let Some((module, cf)) = transform {
                            s.field(module, c"new");
                            push_f32s(s, &cf);
                            unsafe { (api().call)(t, 12, 1) };
                        } else {
                            unsafe { (api().pushnil)(t) };
                        }
                        push_f32s(s, &frame);
                        unsafe { (api().call)(t, 17, 0) };
                    }
                    DragOp::Freeform {
                        press,
                        at,
                        size,
                        shift,
                        alt,
                        tilt,
                    } => {
                        s.field(handlers, c"_dragFreeform");
                        push_f32s(s, &press);
                        push_f32s(s, &at);
                        push_f32s(s, &size);
                        for b in [shift, alt] {
                            unsafe { (api().pushboolean)(t, b as c_int) };
                        }
                        match tilt {
                            Some(b) => unsafe { (api().pushboolean)(t, b as c_int) },
                            None => unsafe { (api().pushnil)(t) },
                        }
                        unsafe { (api().call)(t, 9, 0) };
                    }
                    DragOp::End {
                        commit,
                        stop_collisions,
                        snap_reach,
                        join,
                    } => {
                        if commit {
                            let chs = s.service(c"ChangeHistoryService");
                            reset_first_recording(s, chs);
                        }
                        s.field(handlers, c"_dragEnd");
                        s.str(&label);
                        for b in [commit, stop_collisions] {
                            unsafe { (api().pushboolean)(t, b as c_int) };
                        }
                        s.num(f64::from(snap_reach));
                        unsafe { (api().pushboolean)(t, join as c_int) };
                        unsafe { (api().call)(t, 5, 1) };
                        committed = unsafe { (api().toboolean)(t, -1) != 0 };
                    }
                }
            });
            match r {
                Ok(()) if committed => answer_after_flush(l, request, Reply::Committed),
                Ok(()) if is_end => answer_after_flush(l, request, Reply::Acknowledged),
                Ok(()) => {}
                Err(e) => {
                    cancel_drag(l);
                    fail(request, &e);
                }
            }
        }
        Job::Handles(list) => {
            let r = run(l, |t| {
                let s = S(t);
                s.field(s.field(REGISTRY, c"renium.lua"), c"_handles");
                unsafe { (api().createtable)(t, list.len() as c_int, 0) };
                let array = s.top();
                for (i, &v) in list.iter().enumerate() {
                    s.int(i as i64 + 1);
                    s.num(f64::from(v));
                    unsafe { (api().rawset)(t, array) };
                }
                unsafe { (api().call)(t, 1, 0) };
            });
            if let Err(e) = r {
                fail(request, &e);
            }
        }
        Job::CancelDrag(after) => {
            cancel_drag(l);
            (after.0)();
        }
        Job::After(work) => (work.0)(),
        Job::CompileScripts(generation) => bytecode::ahead(l, generation),
    }
}

fn call_drag(l: L, name: &CStr) {
    let _ = run(l, |t| {
        let s = S(t);
        let handlers = s.field(REGISTRY, c"renium.lua");
        if s.kind(handlers) == T_TABLE {
            s.field(handlers, name);
            unsafe { (api().call)(t, 0, 0) };
        }
    });
}

fn cancel_drag(l: L) {
    if !DRAG_ACTIVE.swap(false, Relaxed) {
        return;
    }
    let _ = run(l, |t| {
        let s = S(t);
        let handlers = s.field(REGISTRY, c"renium.lua");
        if s.kind(handlers) != T_TABLE {
            return;
        }
        s.field(handlers, c"_dragEnd");
        s.str("");
        unsafe {
            (api().pushboolean)(t, 0);
            (api().pushboolean)(t, 0);
        }
        s.num(0.0);
        unsafe {
            (api().pushboolean)(t, 0);
            (api().call)(t, 5, 0);
        }
    });
}

fn cframe_orientation(cf: [f32; 12]) -> [f32; 3] {
    let [_, _, _, r00, _, r02, r10, r11, r12, r20, _, r22] = cf;
    let rx = (-r12).clamp(-1.0, 1.0).asin();
    let (ry, rz) = if r12.abs() < 0.999_999 {
        (r02.atan2(r22), r10.atan2(r11))
    } else {
        ((-r20).atan2(r00), 0.0)
    };
    [rx.to_degrees(), ry.to_degrees(), rz.to_degrees()]
}

fn push_f32s(s: S, vals: &[f32]) {
    for &v in vals {
        s.num(f64::from(v));
    }
}

// A cancelled first command must roll back only the command, not startup services.
unsafe extern "C-unwind" fn lua_prepare_recording(l: L) -> c_int {
    reset_first_recording(S(l), 1);
    0
}

fn reset_first_recording(s: S, chs: c_int) {
    if edit_vm(s.0) && FIRST_RECORDING.swap(false, Relaxed) {
        reset_unrecorded(s, chs);
    }
}

fn reset_unrecorded(s: S, chs: c_int) {
    if [c"GetCanUndo", c"GetCanRedo", c"IsRecordingInProgress"]
        .iter()
        .all(|name| {
            let result = s.method(chs, name, 1, |_| 0);
            unsafe { (api().toboolean)(s.0, result) == 0 }
        })
    {
        s.method(chs, c"ResetWaypoints", 0, |_| 0);
    }
}

const CAMERA_SETTINGS: [&CStr; 9] = [
    c"Camera Speed",
    c"Camera Shift Speed",
    c"Camera Pan Speed",
    c"Camera Mouse Wheel Speed",
    c"Camera Orbit Speed",
    c"CameraMouseMultiplier",
    c"CameraShiftFactor",
    c"CameraRotateShiftFactor",
    c"CameraFocusFillPercent",
];

/// The string at `idx` without copying; valid while it stays on the stack.
fn bytes<'a>(s: S, idx: c_int) -> &'a [u8] {
    let mut len = 0;
    let p = unsafe { (api().tolstring)(s.0, idx, &mut len) };
    if p.is_null() {
        return &[];
    }
    unsafe { std::slice::from_raw_parts(p as *const u8, len) }
}

/// ASCII case-insensitive substring test; `needle` is lowercase.
fn contains(hay: &[u8], needle: &[u8]) -> bool {
    needle.is_empty()
        || hay.windows(needle.len()).any(|w| {
            w.iter()
                .zip(needle)
                .all(|(a, b)| a.to_ascii_lowercase() == *b)
        })
}

// ExtrudeHandlesImplementation.getMinMaxSizes operates on the parts, including
// descendants. Reduce once per selection rather than on each pointer event.
fn part_dimensions(s: S, inst: c_int, size: Option<[f32; 3]>) -> ([f32; 2], bool, bool) {
    let mut span = [f32::MAX, 0_f32];
    let mut count = 0;
    let mut truss = false;
    let mut include = |part, size: [f32; 3]| {
        count += 1;
        truss = count == 1 && avatar::is_a(s, part, "TrussPart");
        for n in size {
            span = [span[0].min(n), span[1].max(n)];
        }
    };
    if let Some(size) = size {
        include(inst, size);
    }
    if has_children(s, inst, 0) {
        let desc = s.method(inst, c"GetDescendants", 1, |_| 0);
        for i in 1..=unsafe { (api().objlen)(s.0, desc) } {
            unsafe { (api().rawgeti)(s.0, desc, i) };
            let part = s.top();
            if avatar::is_a(s, part, "BasePart") {
                include(
                    part,
                    read_vec3(s, s.field(part, c"Size"), [c"X", c"Y", c"Z"]),
                );
            }
            s.truncate(desc);
        }
        s.pop(1);
    }
    (span, truss, count > 1)
}

/// One box as is; several as their world-aligned bounding box.
fn bounds(boxes: &[([f32; 12], [f32; 3])]) -> Option<([f32; 12], [f32; 3])> {
    if let [one] = boxes {
        return Some(*one);
    }
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for (c, size) in boxes {
        for a in 0..3 {
            let ext = 0.5
                * (c[3 + 3 * a].abs() * size[0]
                    + c[4 + 3 * a].abs() * size[1]
                    + c[5 + 3 * a].abs() * size[2]);
            lo[a] = lo[a].min(c[a] - ext);
            hi[a] = hi[a].max(c[a] + ext);
        }
    }
    (!boxes.is_empty()).then(|| {
        let mid = [0, 1, 2].map(|a| (lo[a] + hi[a]) / 2.0);
        (
            [
                mid[0], mid[1], mid[2], 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0,
            ],
            [0, 1, 2].map(|a| hi[a] - lo[a]),
        )
    })
}

struct ClassProps {
    list: Box<[(String, CString)]>,
    sorted: Box<[u16]>,
    /// A shared name can have different engine types or be scriptable on only one class.
    native: HashMap<String, String>,
}

impl ClassProps {
    fn new(list: Vec<(String, CString)>) -> Self {
        let mut sorted: Vec<u16> = (0..list.len() as u16).collect();
        sorted.sort_unstable_by(|&a, &b| list[a as usize].0.cmp(&list[b as usize].0));
        Self {
            list: list.into_boxed_slice(),
            sorted: sorted.into_boxed_slice(),
            native: HashMap::new(),
        }
    }

    fn contains(&self, name: &str) -> bool {
        self.sorted
            .binary_search_by(|&i| self.list[i as usize].0.as_str().cmp(name))
            .is_ok()
    }
}

type Names = Arc<ClassProps>;

fn class_props(s: S, inst: c_int, class: &str, inspect: bool) -> Option<Names> {
    if let Some(cached) = PROPERTY_NAMES
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|m| m[inspect as usize].get(class).cloned())
    {
        if inspect && members::RECHECK.load(Relaxed) {
            members::rows(class, unsafe { (api().topointer)(s.0, inst) });
        }
        return Some(cached);
    }
    let names = Arc::new(probe_properties_lua(s, inst, class, inspect)?);
    PROPERTY_NAMES.lock().unwrap().get_or_insert_default()[inspect as usize]
        .insert(class.to_owned(), names.clone());
    Some(names)
}

/// The inspected selection, and the rows last reported hidden for it.
static INSPECTED: Mutex<(Vec<u64>, Vec<String>)> = Mutex::new((Vec::new(), Vec::new()));

/// Report the rows Studio hides for the inspected selection: for the new one `ids`, or for the
/// current one if a change to it hid or showed any.
fn send_hidden(s: S, objs: c_int, ids: Option<&[u64]>) {
    let mut inspected = INSPECTED.lock().unwrap();
    if let Some(ids) = ids {
        inspected.0 = ids.to_vec();
        inspected.0.sort_unstable();
    }
    let mut classes = HashMap::<String, (Arc<[members::Row]>, Vec<bool>)>::new();
    let base = s.top();
    for &id in &inspected.0 {
        s.int(id as i64);
        unsafe { (api().rawget)(s.0, objs) };
        if s.kind(-1) != T_NIL {
            let inst = s.top();
            let class = std::str::from_utf8(bytes(s, s.field(inst, c"ClassName"))).unwrap_or("");
            let instance = unsafe { (api().topointer)(s.0, inst) };
            if !classes.contains_key(class)
                && let Some(rows) = members::rows(class, instance)
            {
                let hidden = vec![false; rows.len()];
                classes.insert(class.to_owned(), (rows, hidden));
            }
            if let Some((rows, hidden)) = classes.get_mut(class) {
                members::hide(instance, rows, hidden);
            }
        }
        s.truncate(base);
    }
    let mut names: Vec<String> = (classes.values())
        .flat_map(|(rows, hidden)| rows.iter().zip(hidden))
        .filter(|(_, hidden)| **hidden)
        .map(|(row, _)| row.name.clone())
        .collect();
    names.sort_unstable();
    names.dedup();
    if ids.is_some() || names != inspected.1 {
        line(format_args!("properties: hidden {names:?}"));
        send(0, renium_ipc::Message::HiddenProperties(names.clone()));
        inspected.1 = names;
    }
}

/// Studio's widget reads and writes a property through its descriptor, scriptable or not. Give
/// `f` that value of a property only it can reach, by its row.
fn native<T>(
    s: S,
    inst: c_int,
    name: &str,
    f: impl FnOnce(&mut [usize; 8]) -> (T, bool),
) -> Option<T> {
    let class = s.text(s.field(inst, c"ClassName"))?;
    let instance = unsafe { (api().topointer)(s.0, inst) };
    let rows = members::rows(&class, instance)?;
    let row = rows.iter().find(|r| r.name == name)?;
    Some(row.value(instance, f))
}

// The engine's CoordinateFrame stores its rotation first. CFrame.new and
// GetComponents put the position first. Origin and Pivot Offset use this path.
fn frame_components(words: &[usize; 8]) -> [f32; 12] {
    std::array::from_fn(|i| {
        let j = (i + 9) % 12;
        f32::from_bits((words[j / 2] >> (j % 2 * 32)) as u32)
    })
}

fn store_frame(words: &mut [usize; 8], mut components: [f32; 12]) {
    components.rotate_left(3);
    for (word, pair) in words.iter_mut().zip(components.as_chunks::<2>().0) {
        *word = pair[0].to_bits() as usize | ((pair[1].to_bits() as usize) << 32);
    }
}

/// Push a property of `inst`; `ty` is its type if only the engine can read it.
fn push_property(s: S, inst: c_int, name: &str, key: &CStr, ty: Option<&String>) -> c_int {
    let Some(ty) = ty else {
        return s.field(inst, key);
    };
    if ty == "string" {
        let text = native(s, inst, name, |v| {
            let at = if v[3] > 15 {
                v[0] as *const u8
            } else {
                v.as_ptr().cast()
            };
            // SAFETY: an MSVC `std::string`: its text, in place if short, then size and capacity.
            let text = unsafe { std::slice::from_raw_parts(at, v[2]) };
            (text.to_vec(), false)
        });
        let text = text.unwrap_or_default();
        unsafe { (api().pushlstring)(s.0, text.as_ptr() as _, text.len()) };
        return s.top();
    }
    let v = native(s, inst, name, |v| (*v, false)).unwrap_or_default();
    let float = |i: usize| f64::from(f32::from_bits((v[i / 2] >> (i % 2 * 32)) as u32));
    match ty.as_str() {
        "CoordinateFrame" => {
            s.call_global(c"CFrame", c"new", 1, |s| {
                push_f32s(s, &frame_components(&v));
                12
            });
        }
        "bool" => unsafe { (api().pushboolean)(s.0, (v[0] as u8).into()) },
        "int" => {
            s.int((v[0] as i32).into());
        }
        "int64" => {
            s.int(v[0] as i64);
        }
        "float" => {
            s.num(float(0));
        }
        "double" => {
            s.num(f64::from_bits(v[0] as u64));
        }
        "Vector2" => {
            s.call_global(c"Vector2", c"new", 1, |s| {
                (0..2).for_each(|i| {
                    s.num(float(i));
                });
                2
            });
        }
        "Vector3" => {
            s.call_global(c"Vector3", c"new", 1, |s| {
                (0..3).for_each(|i| {
                    s.num(float(i));
                });
                3
            });
        }
        _ => {
            let item = with_cstr(ty, |k| s.field(s.global(c"Enum"), k));
            s.method(item, c"FromValue", 1, |s| {
                s.int((v[0] as i32).into());
                1
            });
        }
    }
    s.top()
}

/// The type of `class`'s property `name` if only the engine can read it.
fn native_type(class: &str, name: &str) -> Option<String> {
    let names = PROPERTY_NAMES.lock().unwrap();
    names.as_ref()?[1].get(class)?.native.get(name).cloned()
}

/// Set a property of `inst`, whose id is `id`, to the value on the stack's top.
fn set_property(s: S, inst: c_int, id: u64, name: &str, key: &CStr) {
    let v = s.top();
    let class = s.field(inst, c"ClassName");
    let ty = native_type(std::str::from_utf8(bytes(s, class)).unwrap_or(""), name);
    s.truncate(v);
    let Some(ty) = ty else {
        return s.set(inst, key);
    };
    let mut text;
    let float = |k: &CStr| (s.number(s.field(v, k)) as f32).to_bits() as usize;
    let mut value = [0; 8];
    if ty == "CoordinateFrame" {
        store_frame(&mut value, read_cframe(s, v));
    } else {
        value[..4].copy_from_slice(&match ty.as_str() {
            "bool" => [unsafe { (api().toboolean)(s.0, v) } as usize, 0, 0, 0],
            "string" => {
                // The engine reads 16 bytes of a string's text however short it is.
                text = bytes(s, v).to_vec();
                let len = text.len();
                text.resize(len + 32, 0);
                [text.as_ptr() as usize, 0, len, len + 16]
            }
            "int" => [s.number(v) as i32 as u32 as usize, 0, 0, 0],
            "int64" => [s.number(v) as i64 as usize, 0, 0, 0],
            "float" => [(s.number(v) as f32).to_bits() as usize, 0, 0, 0],
            "double" => [s.number(v).to_bits() as usize, 0, 0, 0],
            "Vector2" => [float(c"X") | (float(c"Y") << 32), 0, 0, 0],
            "Vector3" => [float(c"X") | (float(c"Y") << 32), float(c"Z"), 0, 0],
            _ => [
                s.number(s.field(v, c"Value")) as i32 as u32 as usize,
                0,
                0,
                0,
            ],
        });
    }
    native(s, inst, name, |v| {
        let n = if ty == "CoordinateFrame" { 6 } else { 4 };
        v[..n].copy_from_slice(&value[..n]);
        ((), true)
    });
    // Scripts get no event for a property they cannot read.
    if asks(s.0) {
        saved_change(s, inst, Some(name));
    }
    record(|d| d.changed.push((id, name.to_owned())));
    s.truncate(v - 1);
}

fn read_props(
    s: S,
    ctx: &ReadCtx,
    inst: c_int,
    id: u64,
    names: &ClassProps,
    range: std::ops::Range<usize>,
    out: &mut Vec<(u64, usize, Value)>,
) {
    let base = s.top();
    for (offset, (name, key)) in names.list[range.clone()].iter().enumerate() {
        let v = push_property(s, inst, name, key, names.native.get(name));
        out.push((id, range.start + offset, read_ctx(s, ctx, v)));
        s.truncate(base);
    }
}

type PropertyBatch<'a> = (&'a ClassProps, &'a [(u64, usize, Value)], &'a [u64]);

fn property_rows<'a>(
    batches: impl IntoIterator<Item = PropertyBatch<'a>>,
) -> Vec<renium_ipc::Property<'a>> {
    let prop = |id, name, value| renium_ipc::Property { id, name, value };
    let mut wire = Vec::new();
    for (names, values, audio_ids) in batches {
        wire.extend(
            values
                .iter()
                .map(|&(id, i, ref v)| prop(id, &names.list[i].0, v.wire())),
        );
        for name in ["AngleAttenuation", "DistanceAttenuation"] {
            if !audio_ids.is_empty() && !names.contains(name) {
                wire.extend(
                    audio_ids
                        .iter()
                        .map(|&id| prop(id, name, renium_ipc::Value::Nil)),
                );
            }
        }
    }
    wire
}

fn send_properties<'a>(
    request: u64,
    next: Option<u64>,
    batches: impl IntoIterator<Item = PropertyBatch<'a>>,
) {
    let wire = property_rows(batches);
    send(
        request,
        renium_ipc::Message::Properties {
            next,
            items: wire.as_slice().into(),
        },
    );
}

fn lua_strs(s: S, list: c_int) -> Vec<String> {
    (1..=unsafe { (api().objlen)(s.0, list) })
        .filter_map(|i| {
            unsafe { (api().rawgeti)(s.0, list, i) };
            let text = s.text(-1);
            s.pop(1);
            text
        })
        .collect()
}

struct ClassSelection {
    names: Option<Names>,
    ids: Vec<u64>,
    values: Vec<(u64, usize, Value)>,
}

fn inspect_selection(l: L, request: u64, ids_in: &[u64], watch: bool) {
    // Qt combines descriptors. Each selected object supplies only its own class's values.
    let mut classes = HashMap::<String, ClassSelection>::new();
    let mut seen = HashSet::with_capacity(ids_in.len());
    let mut live = Vec::with_capacity(ids_in.len());
    let mut has_behaviors = false;
    let _ = run(l, |t| {
        let s = S(t);
        let objs = s.field(REGISTRY, c"renium.objs");
        let base = s.top();
        for &id in ids_in {
            if !seen.insert(id) {
                continue;
            }
            if let Some(inst) = lookup_instance(s, objs, id, true) {
                let class =
                    std::str::from_utf8(bytes(s, s.field(inst, c"ClassName"))).unwrap_or("");
                if let Some(group) = classes.get_mut(class) {
                    group.ids.push(id);
                } else {
                    classes.insert(
                        class.to_owned(),
                        ClassSelection {
                            names: class_props(s, inst, class, true),
                            ids: vec![id],
                            values: Vec::new(),
                        },
                    );
                }
                live.push(id);
            }
            s.truncate(base);
        }
        let svc = s.method(s.global(c"game"), c"FindService", 1, |s| {
            (s.str("AuroraScriptService"), 1).1
        });
        if s.kind(svc) != T_NIL {
            let b = s.method(svc, c"getBehaviorObjects", 1, |_| 0);
            has_behaviors = s.kind(b) == T_TABLE && unsafe { (api().objlen)(t, b) } > 0;
        }
    });
    let mut metas = Vec::new();
    for (class, ClassSelection { names, ids, values }) in &mut classes {
        if names.is_none() {
            *names = readable_properties_fallback(l, ids[0], class, true).ok();
        }
        let Some(names) = names.as_deref() else {
            continue;
        };
        let need_comps = has_behaviors
            || matches!(
                class.as_str(),
                "Terrain" | "MaterialService" | "Path2D" | "AnimationPlayer" | "AnimationTrack"
            );
        let n = names.list.len();
        let batch = Some((need_comps, n != 0));
        values.reserve(ids.len() * n);
        for chunk in ids.chunks(2048) {
            let (start_len, meta_len) = (values.len(), metas.len());
            let ok = run(l, |t| {
                let s = S(t);
                let objs = s.field(REGISTRY, c"renium.objs");
                let ctx = ReadCtx::new(s, s.field(REGISTRY, c"renium.ids"), objs);
                let base = s.top();
                for &id in chunk {
                    if let Some(inst) = lookup_instance(s, objs, id, true) {
                        read_props(s, &ctx, inst, id, names, 0..n, values);
                        metas.extend(read_metadata(s, &ctx, inst, id, batch));
                    }
                    s.truncate(base);
                }
            });
            if ok.is_err() {
                values.truncate(start_len);
                metas.truncate(meta_len);
                for &id in chunk {
                    read_properties_individually(l, id, names, 0, n, values);
                    let _ = run(l, |t| {
                        let s = S(t);
                        let objs = s.field(REGISTRY, c"renium.objs");
                        let ctx = ReadCtx::new(s, s.field(REGISTRY, c"renium.ids"), objs);
                        let inst = instance_with(s, objs, id);
                        metas.extend(read_metadata(s, &ctx, inst, id, batch));
                    });
                }
            }
        }
    }
    if watch {
        let _ = run(l, |t| {
            let s = S(t);
            send_hidden(s, s.field(REGISTRY, c"renium.objs"), Some(&live));
        });
    }
    // A cell names an instance only while all the selected ones refer to it.
    let first = classes.values().flat_map(|group| {
        let rows = group.names.as_ref().map_or(0, |n| n.list.len());
        group.values.iter().take(rows)
    });
    send_references(l, first.map(|v| &v.2));
    metas.into_iter().for_each(send_metadata);
    send_properties(
        request,
        None,
        classes.iter().filter_map(|(class, group)| {
            let audio = matches!(class.as_str(), "AudioEmitter" | "AudioListener");
            Some((
                group.names.as_deref()?,
                group.values.as_slice(),
                if audio { group.ids.as_slice() } else { &[] },
            ))
        }),
    );
}

type Kv = Vec<(String, Value)>;
struct InstanceMeta(u64, Vec<String>, Kv, Kv, Vec<String>, bool);

fn instance_metadata(s: S, ctx: &ReadCtx, inst: c_int, id: u64) {
    if let Some(m) = read_metadata(s, ctx, inst, id, None) {
        send_metadata(m);
    }
}

fn read_metadata(
    s: S,
    ctx: &ReadCtx,
    inst: c_int,
    id: u64,
    batch: Option<(bool, bool)>,
) -> Option<InstanceMeta> {
    let base = s.top();
    let skip = batch.is_some();
    let (want_comps, want_mod) = batch.unwrap_or((true, true));
    let tags = lua_strs(s, s.method(inst, c"GetTags", 1, |_| 0));
    let read = |table| {
        let mut values = Vec::new();
        if s.kind(table) == T_TABLE {
            unsafe { (api().pushnil)(s.0) };
            while unsafe { (api().next)(s.0, table) } != 0 {
                if let Some(name) = s.text(-2) {
                    values.push((name, read_ctx(s, ctx, s.top())));
                }
                s.pop(1);
            }
        }
        values
    };
    let attrs = read(s.method(inst, c"GetAttributes", 1, |_| 0));
    let call_h = |name| {
        let f = s.field(s.field(REGISTRY, c"renium.lua"), name);
        s.dup(inst);
        unsafe { (api().call)(s.0, 1, 1) };
        f
    };
    let (mut details, mut modified) = (Vec::new(), Vec::new());
    if want_comps {
        details = read(call_h(c"_propertyComponents"));
    }
    if want_mod {
        modified = lua_strs(s, call_h(c"_modified"));
    }
    let locked = parent_locked(s, inst);
    s.truncate(base);
    let empty =
        tags.is_empty() && attrs.is_empty() && details.is_empty() && modified.is_empty() && !locked;
    (!skip || !empty).then_some(InstanceMeta(id, tags, attrs, details, modified, locked))
}

fn send_metadata(InstanceMeta(id, tags, attrs, details, modified, parent_locked): InstanceMeta) {
    fn wire(id: u64, v: &[(String, Value)]) -> renium_ipc::Batch<'_, renium_ipc::Property<'_>> {
        v.iter()
            .map(|(name, v)| renium_ipc::Property {
                id,
                name,
                value: v.wire(),
            })
            .collect::<Vec<_>>()
            .into()
    }
    send(
        0,
        renium_ipc::Message::InstanceMetadata {
            id,
            tags,
            attributes: wire(id, &attrs),
            components: wire(id, &details),
            parent_locked,
            modified,
        },
    );
}

fn probe_properties_lua(s: S, inst: c_int, class: &str, inspect: bool) -> Option<ClassProps> {
    let base = s.top();
    let handlers = s.field(REGISTRY, c"renium.lua");
    if s.kind(handlers) != T_TABLE {
        s.truncate(base);
        return None;
    }
    let func = s.field(handlers, if inspect { c"_describe" } else { c"_probe" });
    if s.kind(func) != T_FUNCTION {
        s.truncate(base);
        return None;
    }
    s.dup(inst);
    s.str(class);
    let rows = inspect.then(|| members::rows(class, unsafe { (api().topointer)(s.0, inst) }));
    let rows = rows.flatten();
    if let Some(rows) = &rows {
        unsafe { (api().createtable)(s.0, 0, rows.len() as c_int) };
        let shown = s.top();
        for row in rows.iter() {
            unsafe { (api().pushboolean)(s.0, 1) };
            with_cstr(&row.name, |k| s.set(shown, k));
        }
    } else {
        unsafe { (api().pushnil)(s.0) };
    }
    unsafe { (api().call)(s.0, 3, 1) };
    if inspect {
        type Schema = (Vec<renium_ipc::PropertyDescriptor>, Vec<(String, String)>);
        let schema = serde_json::from_slice::<Schema>(bytes(s, func));
        s.truncate(base);
        let (mut members, native) = schema
            .map_err(|e| line(format_args!("property schema {class}: {e}")))
            .ok()?;
        let native: HashMap<_, _> = native.into_iter().collect();
        for m in members.iter_mut().filter(|m| native.contains_key(&m.name)) {
            let row = rows
                .iter()
                .flat_map(|r| r.iter())
                .find(|r| r.name == m.name);
            m.readonly = row.is_none_or(members::Row::read_only);
        }
        line(format_args!(
            "properties: {class} lists {:?}, native {native:?}",
            members.iter().map(|m| &m.name).collect::<Vec<_>>()
        ));
        let readable = members
            .iter()
            .map(|m| (m.name.clone(), cstr(&m.name)))
            .collect();
        send(0, renium_ipc::Message::PropertySchema { class, members });
        let mut props = ClassProps::new(readable);
        props.native = native;
        return Some(props);
    }
    let n = if s.kind(func) == T_TABLE {
        unsafe { (api().objlen)(s.0, func) }
    } else {
        0
    };
    let mut readable = Vec::with_capacity(n.max(0) as usize);
    for i in 1..=n {
        unsafe { (api().rawgeti)(s.0, func, i) };
        if let Some(name) = s.text(-1) {
            let key = cstr(&name);
            readable.push((name, key));
        }
        s.pop(1);
    }
    s.truncate(base);
    Some(ClassProps::new(readable))
}

fn read_properties_individually(
    l: L,
    id: u64,
    names: &ClassProps,
    start: usize,
    end: usize,
    values: &mut Vec<(u64, usize, Value)>,
) {
    for (offset, (name, key)) in names.list[start..end].iter().enumerate() {
        let mut value = None;
        let _ = run(l, |t| {
            let s = S(t);
            let objs = s.field(REGISTRY, c"renium.objs");
            let ids = s.field(REGISTRY, c"renium.ids");
            let inst = instance_with(s, objs, id);
            let ctx = ReadCtx::new(s, ids, objs);
            let ty = names.native.get(name);
            let v = push_property(s, inst, name, key, ty);
            value = Some(read_ctx(s, &ctx, v));
        });
        if let Some(v) = value {
            values.push((id, start + offset, v));
        }
    }
}

// ObjectBrowserItem::operator< (0x67848e0) orders by descriptor kind
// (0x6786f60), then case-sensitive name. Keep the groups separate while
// reading ReflectionService so only each group's new rows need sorting.
fn object_members(l: L, request: u64, class: &str) {
    let mut rows = Vec::new();
    if let Err(e) = run(l, |t| {
        let s = S(t);
        let reflection = s.service(c"ReflectionService");
        for (kind, method) in [
            (1, c"GetMethodsOfClass"),
            (2, c"GetPropertiesOfClass"),
            (4, c"GetEventsOfClass"),
        ] {
            let list = s.method(reflection, method, 1, |s| {
                s.str(class);
                1
            });
            let start = rows.len();
            if s.kind(list) == T_TABLE {
                avatar::each(s, list, |member| {
                    let ty = s.field(member, if kind == 1 { c"ReturnType" } else { c"Type" });
                    let value = if s.kind(ty) == T_TABLE {
                        [c"EnumType", c"ScriptType", c"EngineType"]
                            .into_iter()
                            .find_map(|k| s.text(s.field(ty, k)))
                    } else {
                        None
                    };
                    rows.push(renium_ipc::ScriptRow {
                        id: 0,
                        line: kind,
                        cells: vec![
                            s.text(s.field(member, c"Name")).unwrap_or_default(),
                            value.unwrap_or_default(),
                            s.text(s.field(member, c"Owner")).unwrap_or_default(),
                        ],
                    });
                });
            }
            s.pop(1);
            rows[start..].sort_unstable_by(|a, b| a.cells[0].cmp(&b.cells[0]));
        }
    }) {
        return fail(request, &e);
    }
    crate::service::send(request, &crate::service::Out::ScriptRows(rows));
}

/// Fallback property probe when `backend.luau` is unavailable.
fn readable_properties_fallback(
    l: L,
    id: u64,
    class: &str,
    inspect: bool,
) -> Result<Names, String> {
    let mut names = Vec::new();
    run(l, |t| {
        let s = S(t);
        let reflection = s.service(c"ReflectionService");
        let list = s.method(reflection, c"GetPropertyNames", 1, |s| {
            s.str(class);
            1
        });
        if s.kind(list) != T_TABLE {
            return;
        }
        let n = unsafe { (api().objlen)(t, list) };
        for i in 1..=n {
            unsafe { (api().rawgeti)(t, list, i) };
            if let Some(name) = s.text(-1) {
                names.push(name);
            }
            s.pop(1);
        }
    })?;
    let mut readable = Vec::with_capacity(names.len());
    for name in names {
        let key = cstr(&name);
        let ok = run(l, |t| {
            let s = S(t);
            let objs = s.field(REGISTRY, c"renium.objs");
            let ids = s.field(REGISTRY, c"renium.ids");
            let inst = instance_with(s, objs, id);
            let ctx = ReadCtx::new(s, ids, objs);
            let v = s.field(inst, &key);
            read_ctx(s, &ctx, v);
        });
        if ok.is_ok() {
            readable.push((name, key));
        }
    }
    let names = Arc::new(ClassProps::new(readable));
    PROPERTY_NAMES.lock().unwrap().get_or_insert_default()[inspect as usize]
        .insert(class.to_owned(), names.clone());
    Ok(names)
}

/// InsertObjectModel tests unparented samples against the actual parent
/// (a Folder delegates up its ancestry). Keep each sample on the stack only
/// for its check so the VM need not retain one of every class.
fn insert_recommendations(l: L, request: u64, parent: u64, classes: &[String]) {
    use renium_ipc::Message::InsertRecommendations;
    let Some(can_add_child) = CAN_ADD_CHILD.get() else {
        // Bundles prepared before this rule use their reflection preferences.
        return send(request, InsertRecommendations(Vec::new().into()));
    };
    let mut results = Vec::with_capacity(classes.len());
    if let Err(e) = run(l, |t| {
        let s = S(t);
        let a = api();
        let target = instance_with(s, s.field(REGISTRY, c"renium.objs"), parent);
        // SAFETY: renium.objs holds live Instance shared_ptr userdatas.
        let parent = unsafe { *((a.topointer)(t, target) as *const usize) };
        let pcall = s.global(c"pcall");
        let new = s.field(s.global(c"Instance"), c"new");
        for class in classes {
            s.truncate(new);
            s.dup(pcall);
            s.dup(new);
            s.str(class);
            unsafe { (a.call)(t, 2, 2) };
            if unsafe { (a.toboolean)(t, -2) } == 0 || s.kind(-1) != T_USERDATA {
                continue;
            }
            // SAFETY: the sample is an Instance.new result. Both instances
            // remain on the stack throughout the check.
            let preferred = unsafe {
                let child = *((a.topointer)(t, -1) as *const usize);
                can_add_child(parent, child, true)
            };
            results.push((class.as_str(), preferred));
        }
    }) {
        fail(request, &e);
    } else {
        send(request, InsertRecommendations(results.into()));
    }
}

// ExplorerPlugin's dropSelectionOntoAsync and renameInstance protect individual
// writes. A locked item must not roll back its movable siblings.
fn explorer_edit(l: L, request: u64, id: u64, name: Option<&str>) {
    unsafe extern "C-unwind" fn rename(l: L) -> c_int {
        S(l).set(1, c"Name");
        0
    }
    unsafe extern "C-unwind" fn reparent(l: L) -> c_int {
        S(l).set(1, c"Parent");
        0
    }

    cancel_drag(l);
    let mut changed = false;
    let mut warnings = Vec::new();
    let result = run(l, |t| {
        let s = S(t);
        let target = instance_with(s, s.field(REGISTRY, c"renium.objs"), id);
        let chs = s.service(c"ChangeHistoryService");
        reset_first_recording(s, chs);
        let token = s.method(chs, c"TryBeginRecording", 1, |s| {
            if let Some(name) = name {
                let old = s.text(s.field(target, c"Name")).unwrap_or_default();
                s.pop(1);
                s.str(&format!("Renaming {old} to {name}"));
            } else {
                s.str("Moving instances");
            }
            1
        });
        let a = api();
        let pcall = s.global(c"pcall");
        let write: CFn = if name.is_some() { rename } else { reparent };
        unsafe { (a.pushcclosurek)(t, write, c"renium".as_ptr(), 0, std::ptr::null()) };
        let setter = s.top();
        let mut assign = |item, value| {
            s.dup(pcall);
            s.dup(setter);
            s.dup(item);
            s.dup(value);
            unsafe { (a.call)(t, 3, 2) };
            if unsafe { (a.toboolean)(t, -2) } != 0 {
                changed = true;
            } else if let Some(error) = s.text(-1) {
                warnings.push(error);
            }
            s.pop(2);
        };
        if let Some(name) = name {
            assign(target, s.str(name));
        } else {
            let list = s.method(s.service(c"Selection"), c"Get", 1, |_| 0);
            for i in 1..=unsafe { (a.objlen)(t, list) } {
                unsafe { (a.rawgeti)(t, list, i) };
                assign(s.top(), target);
                s.pop(1);
            }
        }
        s.truncate(token);
        // recordChangesThroughChangeHistoryService also executes when the VM
        // supplies no recording token (e.g. a running test).
        if s.kind(token) != T_NIL {
            let ops = s.field(s.global(c"Enum"), c"FinishRecordingOperation");
            s.method(chs, c"FinishRecording", 0, |s| {
                s.dup(token);
                s.field(ops, if changed { c"Commit" } else { c"Cancel" });
                2
            });
        }
        for warning in &warnings {
            s.global(c"warn");
            s.str(warning);
            unsafe { (a.call)(t, 1, 0) };
        }
    });
    match result {
        Err(e) => fail(request, &e),
        Ok(()) if !changed && !warnings.is_empty() => send(
            request,
            renium_ipc::Message::TransactionRejected {
                reason: &warnings[0],
            },
        ),
        Ok(()) => answer_after_flush(l, request, Reply::Committed),
    }
}

fn transaction(
    l: L,
    request: u64,
    label: &str,
    edits: &[Edit],
    drag: bool,
    phase: Option<renium_ipc::PropertyPhase>,
) {
    use renium_ipc::PropertyPhase;
    // Both handle drags and property previews retain their own token in the document VM.
    let slot = if drag {
        Some(c"renium.drag")
    } else {
        phase.map(|_| c"renium.property")
    };
    let mut recording = None;
    let mut typed = false;
    let begin = run(l, |t| {
        let s = S(t);
        if let Some(slot) = slot {
            recording = s.text(s.field(REGISTRY, slot));
            typed = recording.is_some();
            if typed || edits.is_empty() {
                return;
            }
        }
        let chs = s.service(c"ChangeHistoryService");
        // Loading an incomplete service tree queues creations until the first recording.
        // Establish the initial snapshot only on a fresh document with no undo or redo.
        reset_first_recording(s, chs);
        let r = s.method(chs, c"TryBeginRecording", 1, |s| {
            if phase.is_some() {
                // PropertiesPlugin/Src/Guest/createStudioHistoryTracker.
                // ChangeHistoryService filters descriptors itself. Archivable, for
                // example, doesn't have the recording flag and creates no waypoint.
                s.str(&format!("Edit{label}"));
                s.str(&format!("Edit property {label}"));
                return 2;
            }
            s.str(label);
            1
        });
        recording = s.text(r);
        if let Some(slot) = slot {
            s.set(REGISTRY, slot);
        }
    });
    match begin {
        Ok(()) if recording.is_none() && slot.is_some() && edits.is_empty() => {
            return answer_after_flush(l, request, Reply::Acknowledged);
        }
        Ok(()) => {}
        Err(e) => return fail(request, &e),
    }
    let applied = run(l, |t| {
        let s = S(t);
        let objs = s.field(REGISTRY, c"renium.objs");
        let ids = s.field(REGISTRY, c"renium.ids");
        let typeof_fn = s.global(c"typeof");
        let base = s.top();
        let push_edit = |inst, name: &str, attribute: bool, value: &Value| {
            if let Value::Typed { kind, text } = value
                && kind == "Expression"
            {
                let handlers = s.field(REGISTRY, c"renium.lua");
                s.field(handlers, c"_evaluateProperty");
                s.str(text);
                if attribute {
                    s.method(inst, c"GetAttribute", 1, |s| {
                        s.str(name);
                        1
                    });
                } else {
                    with_cstr(name, |key| s.field(inst, key));
                }
                let args = if let Some(PropertyPhase::CommitComponent(i)) = phase {
                    s.int(i as i64 + 1);
                    3
                } else {
                    2
                };
                unsafe { (api().call)(s.0, args, 1) };
                s.top()
            } else {
                push_with(s, objs, value)
            }
        };
        for edit in edits {
            match edit {
                Edit::NamedValue(parent, name, value) => {
                    let parent = instance_with(s, objs, *parent);
                    let class = match value {
                        Value::Text(_) => "StringValue",
                        Value::Number(_) => "NumberValue",
                        _ => raise(s, "Expected string or numeric value"),
                    };
                    let node = avatar::find(s, parent, name);
                    if s.kind(node) == T_NIL {
                        let node = avatar::named(s, class, name);
                        push_with(s, objs, value);
                        s.set(node, c"Value");
                        avatar::parent(s, node, parent);
                    } else if avatar::is_a(s, node, class) {
                        push_with(s, objs, value);
                        s.set(node, c"Value");
                    }
                }
                Edit::RigLabel {
                    descriptor,
                    label,
                    value,
                } => adaptive_animation::set(s, objs, *descriptor, label, value),
                Edit::AnimationGraph { graph, changes } => {
                    animation_graph::apply(s, objs, *graph, changes)
                }
                Edit::Path2D { id, points, closed } => {
                    let path = instance_with(s, objs, *id);
                    let knot = s.field(s.global(c"Path2DControlPoint"), c"new");
                    let dim = s.field(s.global(c"UDim2"), c"new");
                    s.method(path, c"SetControlPoints", 0, |s| {
                        unsafe { (api().createtable)(t, points.len() as i32, 0) };
                        let array = s.top();
                        for (i, point) in points.iter().enumerate() {
                            s.num((i + 1) as f64);
                            s.dup(knot);
                            for d in point {
                                s.dup(dim);
                                for &v in d {
                                    s.num(v.into());
                                }
                                unsafe { (api().call)(t, 4, 1) };
                            }
                            unsafe {
                                (api().call)(t, 3, 1);
                                (api().rawset)(t, array);
                            }
                        }
                        1
                    });
                    unsafe { (api().pushboolean)(t, (*closed).into()) };
                    s.set(path, c"Closed");
                    record(|d| d.changed.push((*id, "Attributes".into())));
                }
                Edit::Tag { id, name, present } => {
                    let inst = instance_with(s, objs, *id);
                    s.method(
                        inst,
                        if *present { c"AddTag" } else { c"RemoveTag" },
                        0,
                        |s| {
                            s.str(name);
                            1
                        },
                    );
                }
                Edit::Attribute { id, name, value } => {
                    let inst = instance_with(s, objs, *id);
                    let val = push_edit(inst, name, true, value);
                    s.method(inst, c"SetAttribute", 0, |s| {
                        s.str(name);
                        s.dup(val);
                        2
                    });
                }
                Edit::Set { id, name, value } if phase.is_some() && name.contains('.') => {
                    let inst = instance_with(s, objs, *id);
                    let handlers = s.field(REGISTRY, c"renium.lua");
                    let expression =
                        matches!(value, Value::Typed { kind, .. } if kind=="Expression");
                    let v = if let Value::Typed { text, .. } = value
                        && expression
                    {
                        s.str(text);
                        s.top()
                    } else {
                        push_with(s, objs, value)
                    };
                    s.field(handlers, c"_setPropertyComponent");
                    s.dup(inst);
                    s.str(name);
                    s.dup(v);
                    unsafe { (api().pushboolean)(s.0, expression as c_int) };
                    if let Some(PropertyPhase::CommitComponent(i)) = phase {
                        s.int(i as i64 + 1);
                    } else {
                        unsafe { (api().pushnil)(s.0) };
                    }
                    unsafe { (api().call)(t, 5, 0) };
                    record(|d| d.changed.push((*id, "Attributes".into())));
                }
                // A script's text can be its draft's.
                Edit::Set {
                    id,
                    name,
                    value: Value::Text(text),
                } if name == "Source" => {
                    let inst = instance_with(s, objs, *id);
                    s.field(s.field(REGISTRY, c"renium.lua"), c"_setSource");
                    s.dup(inst);
                    s.str(text);
                    unsafe { (api().call)(t, 2, 0) };
                }
                Edit::Set { id, name, value } => {
                    let inst = instance_with(s, objs, *id);
                    with_cstr(name, |key| {
                        match value {
                            // Checking a PhysicalProperties item builds each instance's value.
                            Value::Typed { kind, text }
                                if kind == "PhysicalProperties" && text.is_empty() =>
                            {
                                let handlers = s.field(REGISTRY, c"renium.lua");
                                s.field(handlers, c"_physics");
                                s.dup(inst);
                                unsafe { (api().call)(t, 1, 1) };
                            }
                            // The wire carries colors as Vector3 [r, g, b].
                            Value::Vector3(rgb)
                                if {
                                    let current = s.field(inst, key);
                                    let tf = s.dup(typeof_fn);
                                    s.dup(current);
                                    unsafe { (api().call)(t, 1, 1) };
                                    let color = bytes(s, tf) == b"Color3";
                                    s.truncate(current - 1);
                                    color
                                } =>
                            {
                                s.call_global(c"Color3", c"new", 1, |s| {
                                    rgb.iter().for_each(|&x| {
                                        s.num(f64::from(x));
                                    });
                                    3
                                });
                            }
                            _ => {
                                push_edit(inst, name, false, value);
                            }
                        }
                        set_property(s, inst, *id, name, key);
                    });
                }
                Edit::Create {
                    parent,
                    class,
                    name,
                    select,
                    insert,
                } => {
                    let p = instance_with(s, objs, *parent);
                    let inst = s.call_global(c"Instance", c"new", 1, |s| {
                        s.str(class);
                        1
                    });
                    let name = name.clone().unwrap_or_else(|| insertion_name(s, p, class));
                    s.str(&name);
                    s.set(inst, c"Name");
                    // InsertObjectUtils gives a new script Studio's template and opens it.
                    let template = match class.as_str() {
                        "Script" | "LocalScript" => Some("print(\"Hello world!\")\n"),
                        "ModuleScript" => Some("local module = {}\n\nreturn module\n"),
                        _ => None,
                    };
                    if let Some(source) = template {
                        s.str(source);
                        s.set(inst, c"Source");
                    }
                    if *insert {
                        new_object(s, inst);
                        let handlers = s.field(REGISTRY, c"renium.lua");
                        s.field(handlers, c"_placeNew");
                        s.dup(inst);
                        unsafe { (api().call)(t, 1, 0) };
                    }
                    s.dup(p);
                    s.set(inst, c"Parent");
                    let id = id_of_with(s, ids, objs, inst);
                    if *select && edits.len() == 1 {
                        set_selection(s, objs, &[id]);
                    }
                    if let Some(source) = template {
                        send_raw_source(0, id, Some([&name, class, ""]), source.as_bytes());
                    }
                }
                Edit::Move { id, parent } => {
                    let inst = instance_with(s, objs, *id);
                    instance_with(s, objs, *parent);
                    s.set(inst, c"Parent");
                }
                Edit::ClearModelPivot(id) => {
                    let handlers = s.field(REGISTRY, c"renium.lua");
                    s.field(handlers, c"_clearModelPivot");
                    instance_with(s, objs, *id);
                    unsafe { (api().call)(t, 1, 0) };
                }
                Edit::PivotTo { id, cframe, scale } => {
                    let inst = instance_with(s, objs, *id);
                    if let Some(scale) = scale {
                        s.method(inst, c"ScaleTo", 0, |s| {
                            s.num(f64::from(*scale));
                            1
                        });
                    }
                    let pose = push_with(s, objs, &Value::CFrame(*cframe));
                    s.method(inst, c"PivotTo", 0, |s| {
                        s.dup(pose);
                        1
                    });
                }
                Edit::Reset { id, name } => {
                    let inst = instance_with(s, objs, *id);
                    s.method(inst, c"ResetPropertyToDefault", 0, |s| {
                        s.str(name);
                        1
                    });
                }
                Edit::Delete(id) => {
                    let inst = instance_with(s, objs, *id);
                    // Terrain or a service among others stays; alone it says why.
                    if edits.len() > 1 && parent_locked(s, inst) {
                        s.truncate(base);
                        continue;
                    }
                    // The history has no step for what goes with Archivable off, so Studio cannot
                    // bring it back.
                    let kept = s.field(inst, c"Archivable");
                    let kept = unsafe { (api().toboolean)(t, kept) } != 0;
                    let archivable = |on: bool| {
                        unsafe { (api().pushboolean)(t, c_int::from(on)) };
                        s.set(inst, c"Archivable");
                    };
                    if !kept {
                        archivable(true);
                    }
                    // Parent = nil keeps the edit undoable, unlike Destroy.
                    unsafe { (api().pushnil)(s.0) };
                    s.set(inst, c"Parent");
                    if !kept {
                        archivable(false);
                    }
                }
            }
            s.truncate(base);
        }
    });
    if applied.is_ok() && ((drag && !edits.is_empty()) || phase == Some(PropertyPhase::Stage)) {
        return answer_after_flush(l, request, Reply::Acknowledged);
    }
    let commit = applied.is_ok() && phase != Some(PropertyPhase::Cancel);
    let mut recorded = true;
    let finish = run(l, |t| {
        let s = S(t);
        if let Some(slot) = slot {
            unsafe { (api().pushnil)(t) };
            s.set(REGISTRY, slot);
        }
        let chs = s.service(c"ChangeHistoryService");
        let enums = s.global(c"Enum");
        let ops = s.field(enums, c"FinishRecordingOperation");
        let op = s.field(ops, if commit { c"Commit" } else { c"Cancel" });
        // Cancel can select the previous waypoint's objects, even for an
        // uncommitted preview. Preserve the active selection across rollback.
        let selection = (phase == Some(PropertyPhase::Cancel)).then(|| {
            let service = s.service(c"Selection");
            (service, s.method(service, c"Get", 1, |_| 0))
        });
        if let Some(recording) = &recording {
            s.method(chs, c"FinishRecording", 0, |s| {
                s.str(recording);
                s.dup(op);
                2
            });
        }
        if let Some((service, items)) = selection {
            s.method(service, c"Set", 0, |s| {
                s.dup(items);
                1
            });
        }
        // Cancel reverts the edits but leaves them redoable; a waypoint truncates that. A plugin
        // may have a recording open: Studio's own edits then set their waypoint too.
        if !commit || recording.is_none() {
            s.method(chs, c"SetWaypoint", 0, |s| {
                s.str(label);
                1
            });
        } else if phase.is_some() {
            let top = s.method(chs, c"GetCanUndo", 2, |_| 0);
            recorded = s.text(top) == Some(format!("Edit{label}"));
        }
    });
    if let Err(e) = finish {
        return fail(request, &format!("FinishRecording: {e}"));
    }

    match applied {
        Ok(()) if !commit => answer_after_flush(l, request, Reply::Acknowledged),
        Ok(()) => {
            for edit in edits {
                // Tags, attributes and Path2D control points reach Properties as metadata.
                if let Edit::Tag { id, .. } | Edit::Attribute { id, .. } | Edit::Path2D { id, .. } =
                    edit
                {
                    record(|d| d.changed.push((*id, "Attributes".into())));
                }
            }
            let reply = if recorded {
                Reply::Committed
            } else {
                Reply::Unrecorded {
                    property: label.to_owned(),
                    typed,
                }
            };
            answer_after_flush(l, request, reply);
        }
        Err(e) => {
            DISCARD.store(true, Relaxed);
            PENDING.store(true, Relaxed);
            send(
                request,
                renium_ipc::Message::TransactionRejected { reason: &e },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_exception_leaves_no_data_model_locked() {
        static HELD: AtomicUsize = AtomicUsize::new(0);
        const CLOSED: usize = 1;
        unsafe extern "C-unwind" fn lock(_: *mut [usize; 16], model: usize, _: u32) {
            if model == CLOSED {
                // SAFETY: as Studio's own.
                unsafe { crate::task::throws() }
            }
            HELD.fetch_add(1, Relaxed);
        }
        unsafe extern "C-unwind" fn unlock(_: *mut [usize; 16]) {
            HELD.fetch_sub(1, Relaxed);
        }
        let instance = 0;
        let _ = HOLD.set(Hold {
            lock,
            unlock,
            instance,
        });
        // SAFETY: the functions above.
        let ended = unsafe {
            crate::task::completes(|| {
                let _ = locked(0, || crate::task::throws());
            })
        };
        assert!(!ended);
        // SAFETY: the functions above.
        assert!(unsafe { locked(CLOSED, || unreachable!()) }.is_err());
        assert_eq!(HELD.load(Relaxed), 0);
    }

    #[test]
    fn a_box_ends_an_opening_only_when_the_place_does_not_come() {
        // Progress, a box, its answer (or Try Again), and the end of the progress: the place comes
        // (y) or does not (n). The LinkedSource prompt can come just before or after its place.
        for (events, failed) in [
            ("pyba", 0),
            ("pbapy", 0),
            ("pbya", 0),
            ("pnba", 1),
            ("pbna", 1),
            ("pban", 1),
            ("pbapn", 1),
            ("pbnrpy", 0),
        ] {
            for event in events.chars() {
                match event {
                    'p' => opening_progress(true, false),
                    'b' => box_shown(),
                    'a' | 'r' => box_answered(event == 'r'),
                    _ => opening_progress(false, event == 'y'),
                }
            }
            let mut jobs = QUEUES[Job::StartPage.kind() as usize].jobs.lock().unwrap();
            let all = jobs.len();
            jobs.retain(|(_, job)| !matches!(job, Job::StartPage));
            let pages = all - jobs.len();
            drop(jobs);
            assert_eq!((pages, OPENING.load(Relaxed)), (failed, 0), "{events}");
        }
    }

    #[test]
    fn with_cstr_matches_cstr_across_lengths_and_nuls() {
        let long = "x".repeat(200);
        let boundary = "a".repeat(127);
        let over = "b".repeat(128);
        for case in [
            "",
            "Name",
            "ClassName",
            "a\0b\0c",
            "\0",
            &boundary,
            &over,
            &long,
        ] {
            let expected = cstr(case);
            with_cstr(case, |got| assert_eq!(got, expected.as_c_str()));
        }
    }

    #[test]
    fn class_props_binary_search_exact() {
        let raw = ["Size", "Anchored", "Position", "Name", "CFrame", "Color"];
        let list: Vec<_> = raw.iter().map(|&s| (s.to_owned(), cstr(s))).collect();
        let props = ClassProps::new(list);
        for (i, &name) in raw.iter().enumerate() {
            assert_eq!(props.list[i].0, name);
            assert!(props.contains(name));
        }
        for absent in ["", "Anchor", "Name2", "Zebra", "size"] {
            assert!(!props.contains(absent));
        }
    }

    #[test]
    fn pivot_rows_round_trip_native_coordinate_frames() {
        let frame = [6., 8., 10., 0., -1., 0., 1., 0., 0., 0., 0., 1.];
        let mut words = [0; 8];
        store_frame(&mut words, frame);
        assert_eq!(words[0], ((-1f32).to_bits() as usize) << 32);
        assert_eq!(words[5] as u32, 8f32.to_bits());
        assert_eq!(frame_components(&words), frame);
    }

    #[test]
    fn selection_uses_each_class_schema_and_value_type() {
        let a = ClassProps::new(vec![("Value".into(), cstr("Value"))]);
        let b = ClassProps::new(vec![
            ("Other".into(), cstr("Other")),
            ("Value".into(), cstr("Value")),
        ]);
        let first = [(1, 0, Value::Text("one".into()))];
        let second = [(2, 0, Value::Integer(3)), (2, 1, Value::Bool(true))];
        let batches: [PropertyBatch<'_>; 2] = [(&a, &first, &[]), (&b, &second, &[])];
        let items: Vec<_> = property_rows(batches)
            .into_iter()
            .map(|p| (p.id, p.name, p.value))
            .collect();
        assert_eq!(
            items,
            [
                (1, "Value", first[0].2.wire()),
                (2, "Other", second[0].2.wire()),
                (2, "Value", second[1].2.wire()),
            ]
        );
    }

    #[test]
    fn contains_case_insensitive_ascii() {
        assert!(contains(b"ReniumProbePart", b"reniumprobe"));
        assert!(contains(b"Part", b""));
        assert!(!contains(b"Part", b"parts"));
        assert!(!contains(b"MeshPart", b"weld"));
    }

    #[test]
    fn bounds_single_and_multi_box() {
        assert!(bounds(&[]).is_none());
        let id = [1.0, 2.0, 3.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        assert_eq!(
            bounds(&[(id, [4.0, 6.0, 8.0])]),
            Some((id, [4.0, 6.0, 8.0]))
        );
        let b2 = [5.0, 2.0, 3.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        let (cf, sz) = bounds(&[(id, [2.0, 2.0, 2.0]), (b2, [2.0, 4.0, 6.0])]).unwrap();
        assert_eq!([cf[0], cf[1], cf[2]], [3.0, 2.0, 3.0]);
        assert_eq!(sz, [6.0, 4.0, 6.0]);
    }

    #[test]
    fn lua_command_waits_for_next_step_so_output_precedes_commit() {
        let q = &QUEUES[Kind::Edit as usize];
        q.jobs.lock().unwrap().clear();
        q.pending.store(false, Release);
        REPLIES.lock().unwrap().clear();
        PENDING.store(false, Release);

        let req = 42;
        q.jobs.lock().unwrap().push_back((
            req,
            Job::Lua {
                name: "run",
                args: "{\"code\":\"print('renium command ran')\"}".into(),
                raw: Raw(Vec::new()),
            },
        ));
        q.pending.store(true, Release);

        let mut events = Vec::new();
        let flush_replies = |events: &mut Vec<&'static str>| {
            let replies = std::mem::take(&mut *REPLIES.lock().unwrap());
            PENDING.store(false, Release);
            for (r, reply, _) in replies {
                if r == req && matches!(reply, Reply::Service(crate::service::Out::Committed)) {
                    events.push("TransactionCommitted");
                }
            }
        };

        // Step 1: RunCommand runs inside Edit Heartbeat and queues a flush-before-reply commit.
        let mut deferred = false;
        drain_with(
            Kind::Edit,
            |r, _job| answer(r, Reply::Service(crate::service::Out::Committed), true),
            || {
                deferred = true;
                true
            },
        );
        // Same-step task.defer fires BEFORE the next step's LogService.MessageOut.
        if deferred {
            flush_replies(&mut events);
        }
        assert!(
            !deferred,
            "Job::Lua must not schedule a same-step deferred flush before LogService.MessageOut"
        );
        assert!(
            q.pending.load(Acquire),
            "Edit queue must stay pending for the next Heartbeat flush"
        );

        // Step 2: LogService.MessageOut delivers the command's print, then Heartbeat flushes.
        events.push("OutputMessage");
        flush_replies(&mut events);
        assert_eq!(events, ["OutputMessage", "TransactionCommitted"]);

        // Native non-Lua Edit mutations still defer-flush in the same step.
        q.jobs
            .lock()
            .unwrap()
            .push_back((req + 1, Job::Select(vec![1])));
        q.pending.store(true, Release);
        let mut native_deferred = false;
        drain_with(
            Kind::Edit,
            |r, _job| answer(r, Reply::Committed, true),
            || {
                native_deferred = true;
                true
            },
        );
        assert!(native_deferred);
        REPLIES.lock().unwrap().clear();
        PENDING.store(false, Release);
        q.pending.store(false, Release);
    }

    #[test]
    fn a_stop_that_crosses_the_end_of_its_test_changes_nothing() {
        use renium_ipc::PlayState::{Starting, Stopped, Stopping};
        assert!(!super::follows(Stopped, Stopping));
        for state in [Starting, Stopped] {
            assert!(super::follows(Stopped, state));
        }
        assert!(super::follows(Starting, Stopping));
    }
}
