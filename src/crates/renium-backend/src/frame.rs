//! The viewport's frames and the engine's frame loop.
//!
//! **Gate.** The engine steps its sessions and renders its views when Qt delivers the event
//! type it registers as "RenderViewUpdate" (prep records where the type is cached); each
//! delivery posts the next one. The bridge filters every event of that type on the main
//! thread, and holds it and pauses fast timers until a request arrives, unless Luau of the
//! place or of a plugin, or a tween, needs the next step (see `own_work`).
//!
//! **Surface.** The viewport chain's buffer is a bridge-owned texture in the chain's own
//! format, shared by NT handle with a keyed mutex: the engine renders into it directly. The
//! bridge holds key 0 while the engine draws; a requested frame releases key 1 at `Present`
//! and is announced with `FrameReady`; the consumer acquires 1 and releases 0, and the
//! bridge acquires 0 again before the engine's next step.
use crate::d3d::{Guid, HRESULT, Raw, query, release, slot};
use crate::speed::Speed;
use crate::trace::{self, line};
use crate::worker::code;
use renium_ipc::{Message, WidgetKind, patience::awake};
use serde::Deserialize;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Deserialize)]
pub struct Rules {
    /// RVA of the engine's cached "RenderViewUpdate" event type.
    pub update_event_type: u32,
    /// RVA of `DataModelPatchConfigurer`'s background-preload vtable slot.
    #[serde(default)]
    pub patch_preload_slot: u32,
    /// Expected unmodified function RVA held by `patch_preload_slot`.
    #[serde(default)]
    pub patch_preload: u32,
    /// The function that reads the patch, its prologue, and where the configurer has what it takes.
    #[serde(default)]
    pub patch_read: [u32; 4],
    /// Its calls that put down in one record of the loader which patch was read.
    #[serde(default)]
    pub patch_notes: [u32; 5],
    #[serde(default)]
    pub patch_chunk: [u32; 2],
    #[serde(default)]
    pub patch_text: Option<[u32; 2]>,
    #[serde(default)]
    pub patch_tree: Option<crate::patch::tree::Rules>,
    /// What reads a table of the interface's texts, its prologue, and the slot of what looks one up.
    #[serde(default)]
    pub studio_text: [u32; 3],
    /// The slot of what reads a file for `AssetReader`, and what makes a buffer of bytes it did not
    /// allocate.
    #[serde(default)]
    pub content: [u32; 2],
    #[serde(default)]
    pub pools: crate::pools::Rules,
    #[serde(default)]
    pub unknown: crate::unknown::Rules,
    /// Server event subscription, notification, GUI replicators and watcher checks.
    #[serde(default)]
    pub gui_events: Vec<u32>,
    /// Initial calls to SetEnabled, its call that tells of a change with the length of that function's
    /// prologue, Clear, the recording signals in Edit, and what notes where parts are before a run.
    #[serde(default)]
    pub open_history: [u32; 10],
    /// What has the copies of the patch that wait for their check, and what checks them.
    #[serde(default)]
    pub patch_check: [u32; 2],
    /// What makes the DataModels of a test, and its prologue.
    #[serde(default)]
    pub test_start: [u32; 2],
    /// What writes the place for a test, its prologue, and where in that the camera lies.
    #[serde(default)]
    pub place_write: [u32; 3],
    /// The call in that for the text alone, what adds a chunk to it, what has a DataModel do some
    /// work, both with their prologues, the table of the work that writes the place, and the
    /// call for the header of a file that is read, with the prologue of what that calls.
    #[serde(default)]
    pub place_stream: [u32; 8],
    #[serde(default)]
    pub place_numbers: [u32; 4],
    /// The slots of the calls that stop the engine's picture and let it go on.
    #[serde(default)]
    pub throttle: u32,
    /// The slots of the calls that end a DataModel, let its game end and lock it, where it has its
    /// state, the function that gives one of its jobs its turn, and the prologue of that.
    #[serde(default)]
    pub closing: [u32; 5],
    /// What waits until nobody works in a DataModel any more, and what takes its lock and lets go.
    #[serde(default)]
    pub closing_wait: [u32; 3],
    /// The slot by which the server's side of a player's connection comes to a DataModel or leaves it, that
    /// of the job that takes out those that are lost, what the job does with one, and where it has its
    /// DataModel.
    #[serde(default)]
    pub replicator: [u32; 4],
    /// The slot of the job that writes what a game saves. In the job: its service and the seconds since it
    /// looked. In the service: whether an end waits, for how many more seconds, and whom it then calls.
    #[serde(default)]
    pub saves: [u32; 6],
    /// ClosePlace, its prologue, and the key and getter for task-local data.
    #[serde(default)]
    pub close_place: [u32; 4],
    /// What makes the queue of the plugin settings to write, and its prologue.
    #[serde(default)]
    pub settings_queue: [u32; 2],
    /// What takes the version of a package as it comes, its prologue, what says why one did not, and
    /// the methods of the callback that `SetPackageVersion` hands to it.
    #[serde(default)]
    pub package_version: [u32; 4],
    /// What starts Roblox's own interface scripts in a DataModel, and its prologue.
    #[serde(default)]
    pub interface: [u32; 2],
    /// What names a running task, the pointer to what runs them, and the functions that wrap a
    /// closure, start a fiber with it and let go of that.
    #[serde(default)]
    pub task: [u32; 5],
    /// The slot that brings a DataModel to the server's part of the debugger or takes it away, and
    /// what has that let go of Studio's part.
    #[serde(default)]
    pub debugger_end: [u32; 2],
    /// The function that does the same for Studio's part, and the prologue of that.
    #[serde(default)]
    pub debugger_heard: [u32; 2],
    /// Where the debugger appends its two signal subscriptions. See `forget`.
    #[serde(default)]
    pub debugger_signals: [u32; 4],
    #[serde(default)]
    pub debugger_pause: ([[u32; 2]; 5], [u32; 3]),
    /// Where AppBridge listens to VRService on switching DataModels.
    #[serde(default)]
    pub vr_listener: u32,
    #[serde(default)]
    pub vr_inline: [u32; 2],
    /// What hears in the debugger that a connection ends and keeps it in a list: the function, its
    /// prologue and where the list is. See `forget`.
    #[serde(default)]
    pub ended: [[u32; 3]; 3],
    /// Erases from the first two of these lists, and what takes a node out of the tree that the third
    /// is and destroys it.
    #[serde(default)]
    pub ended_erase: u32,
    #[serde(default)]
    pub ended_tree: [u32; 2],
    /// What gives one of the two sides of the debugger's streams, its prologue and where these have it.
    #[serde(default)]
    pub sides: [[u32; 3]; 2],
    /// The slot by which the debugger's streams close, and what one does before it tells its peer.
    #[serde(default)]
    pub stream_close: [u32; 2],
    /// The slot by which `ContextActionService` hears of its DataModel, and its `UnbindAllActions`.
    #[serde(default)]
    pub actions_end: [u32; 2],
    /// Action bindings in the service, their core vector, how to copy a name and unbind it.
    #[serde(default)]
    pub core_actions: [u32; 4],
    /// The slot by which a sign or a drag detector hears that it was moved, and where it holds others
    /// that can be above it. See `forget::let_go`.
    #[serde(default)]
    pub pins: Vec<Vec<u32>>,
    #[serde(default)]
    pub ribbon_models: [u32; 2],
    #[serde(default)]
    pub ribbon_by_id: u32,
    #[serde(default)]
    pub button_states: [u32; 4],
    #[serde(default)]
    pub action_states: [u32; 3],
    #[serde(default)]
    pub mem_signals: [u32; 4],
    #[serde(default)]
    pub mem_headers: [u32; 2],
    #[serde(default)]
    pub intern_tables: [u32; 5],
    #[serde(default)]
    pub product_answer: [u32; 2],
    #[serde(default)]
    pub texture_packs: [u32; 2],
    #[serde(default)]
    pub pack_replies: [u32; 4],
    #[serde(default)]
    pub picture_retry: [u32; 6],
    #[serde(default)]
    pub expired_timer: [u32; 3],
    #[serde(default)]
    pub arena_writers: [u32; 3],
    #[serde(default)]
    pub storage_writer: u32,
    #[serde(default)]
    pub add_task: Vec<u32>,
    /// What takes the message that an object was taken out of its parent, its prologue, and what
    /// forgets the record of one.
    #[serde(default)]
    pub removed: [u32; 3],
    /// Where the handler of an added child looks for its parent's record, and where a record
    /// says that somebody has asked for the children.
    #[serde(default)]
    pub child_added: [u32; 2],
    /// What starts the test a plugin asks for, its prologue, where its object has the test, and where
    /// the request has the kind of it, and a `RunService` its state.
    #[serde(default)]
    pub test_ask: [u32; 5],
    /// The move into the outgoing StudioTestService message and its prologue.
    #[serde(default)]
    pub test_post: [u32; 2],
    /// The slot by which such a test hears that Studio is back in Edit, and where it has that its start
    /// failed.
    #[serde(default)]
    pub test_over: [u32; 2],
    /// The slot of the deleting destructor of a test with a server, those of what takes the
    /// server's question for the test's arguments and its result, and that of what ends a test once
    /// none of its processes is left.
    #[serde(default)]
    pub test_messages: [u32; 4],
    /// The slots of the deleting destructor and the step of what streams a world's models, and the two
    /// functions that note a model for its next step, each with its prologue.
    #[serde(default)]
    pub noted_models: [u32; 5],
    /// What gives a script editor a new document, and its prologue.
    #[serde(default)]
    pub new_document: [u32; 2],
    #[serde(default)]
    pub test_stop: [u32; 5],
    /// What takes a test to another place, and what refuses that, each with its prologue.
    #[serde(default)]
    pub test_moves: [u32; 4],
    #[serde(default)]
    pub stm_stack_alloc: u32,
    #[serde(default)]
    pub stm_stack_prologue: u8,
    /// Where the lists of unused stacks lie in the fibers' pool.
    #[serde(default)]
    pub stm_stack_lists: [u32; 2],
    /// What takes from these lists, and its prologue.
    #[serde(default)]
    pub stm_take: [u32; 2],
    #[serde(default)]
    pub sdl_init: u32,
    #[serde(default)]
    pub sdl_init_sub: u32,
    /// The slot that switches a plugin's ribbon button, and its action's offset.
    #[serde(default)]
    pub plugin_button: [u32; 2],
    /// The slots of `step(job, stats)` of the jobs that raise `Heartbeat` and `PreRender`.
    #[serde(default)]
    pub job_steps: [u32; 3],
    /// The same slot of PhysicsJob and the offset of its DataModel.
    #[serde(default)]
    pub physics_job: [u32; 2],
    /// RVA of the vtable slot of a `WorldModel`'s `step(world, seconds: f32, parts: shared_ptr, all)`,
    /// and of the function that finds an object's DataModel.
    #[serde(default)]
    pub world_step: [u32; 2],
    /// See `beat`.
    #[serde(default)]
    pub beat: [u32; 5],
    #[serde(default)]
    pub profiler: Profiler,
    #[serde(default)]
    pub style_parts: u32,
    #[serde(default)]
    pub fixed: std::collections::BTreeMap<usize, crate::fixed::Place>,
    #[serde(default)]
    pub cut_rows: [u32; 3],
    #[serde(default)]
    pub nesting: [[u32; 2]; 2],
    #[serde(default)]
    pub drag_changes: [[u32; 2]; 4],
    #[serde(default)]
    pub path_cost: u32,
    #[serde(default)]
    pub scripted_step: [u32; 2],
    #[serde(default)]
    pub given_bytes: u32,
    #[serde(default)]
    pub sweep_part: [u32; 3],
    #[serde(default)]
    pub joint_pose: [u32; 4],
    #[serde(default)]
    pub component_check: u32,
    #[serde(default)]
    pub collision_shape: [u32; 2],
    #[serde(default)]
    pub history_steps: [u32; 9],
    #[serde(default)]
    pub layout_checks: [[u32; 2]; 3],
    #[serde(default)]
    pub layout_parent: [u32; 2],
    #[serde(default)]
    pub samples: [u32; 7],
    #[serde(default)]
    pub vorbis: [u32; 7],
    #[serde(default)]
    pub layout_owner: [u32; 8],
    #[serde(default)]
    pub layout_fields: Option<[u32; 3]>,
    #[serde(default)]
    pub reference_properties: [u32; 7],
    #[serde(default)]
    pub instance_casts: ([u32; 9], [u32; 7]),
    #[serde(default)]
    pub fit_runs: [u32; 2],
    #[serde(default)]
    pub shaping: [u32; 4],
    #[serde(default)]
    pub mip_levels: [u32; 2],
    #[serde(default)]
    pub join_tasks: u32,
    #[serde(default)]
    pub shared_strings: [u32; 6],
    #[serde(default)]
    pub terrain_queue: [u32; 2],
    #[serde(default)]
    pub terrain_length: u32,
    #[serde(default)]
    pub terrain_grid: u32,
    #[serde(default)]
    pub terrain_write: u32,
    #[serde(default)]
    pub count_flag: [u32; 2],
    /// What allocates for later tests: a milestone of loading, a session's record, the numbers
    /// and texts kept for each peer, a request's record and an entry of the renderer's debug
    /// drawing, each with what a detour takes. Zero where unmatched.
    #[serde(default)]
    pub kept: [[u32; 2]; 6],
    /// Single calls that do: `new` of an engine context, the table of its modules, `new` of a
    /// milestone's entry, a new line of the log's history and the texts of one that replaces
    /// the oldest.
    #[serde(default)]
    pub kept_calls: [u32; 8],
    #[serde(default)]
    pub hulls: Vec<u32>,
    #[serde(default)]
    pub shared_hulls: [u32; 4],
    #[serde(default)]
    pub move_calls: [u32; 6],
    #[serde(default)]
    pub event_calls: [u32; 12],
    #[serde(default)]
    pub checked_methods: [[u32; 2]; 6],
    #[serde(default)]
    pub checked_calls: [u32; 5],
    #[serde(default)]
    pub property_calls: [u32; 6],
    #[serde(default)]
    pub child_signal: u32,
    #[serde(default)]
    pub terrain_contacts: [u32; 6],
    #[serde(default)]
    pub style_link: [u32; 3],
    #[serde(default)]
    pub drag_detectors: [[u32; 3]; 2],
    #[serde(default)]
    pub drag_turn: u32,
    #[serde(default)]
    pub animation_track: [u32; 3],
    #[serde(default)]
    pub voice_speed: u32,
    #[serde(default)]
    pub object_checks: [[u32; 2]; 6],
    #[serde(default)]
    pub humanoid_workspace: u32,
    #[serde(default)]
    pub materials: [u32; 17],
    #[serde(default)]
    pub pack_shift: u32,
    #[serde(default)]
    pub physics_steps: [u32; 7],
    #[serde(default)]
    pub table_row: [u32; 3],
    #[serde(default)]
    pub union_uploads: [u32; 8],
    #[serde(default)]
    pub redirect_cache: [u32; 3],
    #[serde(default)]
    pub primitive_alloc: Option<u32>,
    /// The calls by which the touch service reads the clock (touch.rs).
    #[serde(default)]
    pub touch_clock: [u32; 7],
    /// See `counters::install`.
    #[serde(default)]
    pub start_counters: [u32; 2],
    #[serde(default)]
    pub counters_answered: [u32; 2],
    #[serde(default)]
    pub user_agent: [u32; 4],
    /// See `shapes::install`.
    #[serde(default)]
    pub shapes: [u32; 10],
    /// The theme manager's `apply` and its prologue.
    #[serde(default)]
    pub theme: [u32; 2],
    /// The stub that turns a joining player's texts into the place's owner and chat.
    #[serde(default)]
    pub join_enum: u32,
    /// What tells the engine's own cameras which keys that move them are held, and its prologue.
    #[serde(default)]
    pub camera_keys: [u32; 2],
    /// Paints the border around Studio's own 3D view.
    #[serde(default)]
    pub view_border: u32,
    #[serde(default)]
    pub view_cursor: u32,
    #[serde(default)]
    pub diagnostics_view: u32,
    #[serde(default)]
    pub lighting_result: [u32; 2],
    /// What gives a script the arguments of a call, and its prologue.
    #[serde(default)]
    pub push_arguments: [u32; 2],
    /// What works through the tasks of a place, and its prologue.
    #[serde(default)]
    pub place_tasks: [u32; 2],
    /// The slot by which `PatchBundlerFileWatch` hears of its DataModel, and where it has that it
    /// watches.
    #[serde(default)]
    pub file_watch: [u32; 2],
    /// What `IncrementalPatchBuilder` builds with, its prologue, and where that has whether it was
    /// started.
    #[serde(default)]
    pub patch_build: [u32; 3],
    /// What ends the move of `WorldRoot:IKMoveTo`, its prologue, and where that has its parts.
    #[serde(default)]
    pub move_end: [u32; 3],
    #[serde(default)]
    pub settings: Settings,
    #[serde(default)]
    pub headless: crate::headless::Rules,
}

/// The account settings used for a test player, see `renium-prep`.
#[derive(Clone, Copy, Default, Deserialize)]
pub struct Settings {
    pending: u32,
    answered: u32,
    id: u32,
    age: u32,
    known: u32,
    copy: u32,
    copy_prologue: u8,
}

#[derive(Default, Deserialize)]
pub struct Profiler {
    label: u32,
    label_prologue: u8,
    state: u32,
    groups: u32,
    #[serde(default)]
    idle: Option<[u32; 7]>,
}

static LABEL: AtomicUsize = AtomicUsize::new(0);
static PROFILER_STATE: AtomicUsize = AtomicUsize::new(0);
static PROFILER_GROUPS: AtomicUsize = AtomicUsize::new(0);
static PROFILER_IDLE: OnceLock<[usize; 7]> = OnceLock::new();

static TYPE_ADDRESS: AtomicUsize = AtomicUsize::new(0);
static VIRTUAL_PROTECT: AtomicUsize = AtomicUsize::new(0);
static STM_ALLOC_TRAMP: AtomicUsize = AtomicUsize::new(0);
static STM_LAZY_READY: AtomicBool = AtomicBool::new(false);
/// The pool of the fibers, how far apart the groups of its lists are and where they begin in one.
static STM_POOL: AtomicUsize = AtomicUsize::new(0);
static STM_LISTS: OnceLock<[usize; 2]> = OnceLock::new();
/// The powers of two that stacks were asked for.
static STM_SIZES: AtomicUsize = AtomicUsize::new(0);
/// What a fiber's stack has at first. The rest comes page by page as it is used.
const INIT_COMMIT: usize = 0x1000;
/// Address space for the stack of a fiber. Nearly all of Studio's have 256 KB, which instances that lie
/// some hundreds deep in one another fill when a place is saved as text, and some thousands when one is
/// opened or a server sends them to its players. Not more than this: Wine holds a byte for each page of
/// the hundreds of stacks that there are, also when they are gone.
const FIBER_STACK: usize = 4 << 20;
static SDL_INIT_SUB: AtomicUsize = AtomicUsize::new(0);
static SDL_DEFERRED: AtomicBool = AtomicBool::new(false);
static SDL_NOTIFY: AtomicUsize = AtomicUsize::new(0);
static CM_UNREGISTER: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn set_virtual_protect(genuine: usize) {
    VIRTUAL_PROTECT.store(genuine, Release);
}

pub(crate) unsafe extern "system" fn virtual_protect_hook(
    addr: *mut core::ffi::c_void,
    size: usize,
    new_prot: u32,
    old_prot: *mut u32,
) -> i32 {
    use windows_sys::Win32::System::Memory::*;
    let genuine: unsafe extern "system" fn(*mut core::ffi::c_void, usize, u32, *mut u32) -> i32 =
        unsafe { std::mem::transmute(VIRTUAL_PROTECT.load(Acquire)) };
    if new_prot == (PAGE_READWRITE | PAGE_GUARD) && size == 0x1000 && STM_LAZY_READY.load(Acquire) {
        let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { VirtualQuery(addr, &mut mbi, size_of::<MEMORY_BASIC_INFORMATION>()) } != 0
            && mbi.AllocationBase == addr
            && mbi.State == MEM_COMMIT
            && mbi.RegionSize >= 0x1_0000
        {
            let guard = addr as usize + mbi.RegionSize - INIT_COMMIT - 0x1000;
            if unsafe { guard_stack(addr as usize, guard) } != 0 {
                if !old_prot.is_null() {
                    unsafe { *old_prot = mbi.Protect };
                }
                return 1;
            }
        }
    }
    unsafe { genuine(addr, size, new_prot, old_prot) }
}

unsafe extern "C" fn stm_stack_alloc_hook(
    a1: usize,
    a2: usize,
    a3: usize,
    a4: usize,
    a5: usize,
) -> usize {
    use windows_sys::Win32::System::Memory::{
        MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_GUARD, VirtualQuery,
    };
    let orig: unsafe extern "C" fn(usize, usize, usize, usize, usize) -> usize =
        unsafe { std::mem::transmute(STM_ALLOC_TRAMP.load(Acquire)) };
    // It takes one from the lists, and `stm_take_hook` makes what is not there.
    let a2 = match STM_TAKE.load(Acquire) {
        0 => a2,
        _ => FIBER_STACK,
    };
    let fiber = unsafe { orig(a1, a2, a3, a4, a5) };
    if STM_POOL.load(Relaxed) == 0 {
        STM_POOL.store(a1, Release);
    }
    let size = 1 << a2.ilog2();
    if STM_SIZES.load(Relaxed) & size == 0 {
        STM_SIZES.fetch_or(size, Release);
    }
    if fiber != 0 {
        let (stack_base, init_rsp) = unsafe {
            (
                *(fiber as *const usize).add(5),
                *(fiber as *const usize).add(7),
            )
        };
        let (mut m1, mut m2): (MEMORY_BASIC_INFORMATION, MEMORY_BASIC_INFORMATION) =
            unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
        let sz = size_of::<MEMORY_BASIC_INFORMATION>();
        if stack_base != 0
            && init_rsp != 0
            && unsafe { VirtualQuery(stack_base as _, &mut m1, sz) } != 0
            && m1.AllocationBase as usize == stack_base
            && m1.State == MEM_RESERVE
            && unsafe { VirtualQuery((stack_base + m1.RegionSize) as _, &mut m2, sz) } != 0
            && m2.AllocationBase as usize == stack_base
            && (m2.Protect & PAGE_GUARD) != 0
        {
            unsafe {
                *(init_rsp as *mut usize).add(1) = stack_base + m1.RegionSize + m2.RegionSize
            };
        }
    }
    fiber
}

/// The objects at the end of a list of the scheduler that never had a use and have no memory now.
struct Aside {
    list: usize,
    power: u32,
    from: usize,
    end: usize,
    size: usize,
    /// Whether the fourth word of each points to what lies 64 bytes behind its start.
    inner: bool,
}

static STM_TAKE: AtomicUsize = AtomicUsize::new(0);
/// Fibers that left the scheduler's lists for good, with the size of each stack and when it left.
static LEFT: Mutex<Vec<(usize, usize, Duration)>> = Mutex::new(Vec::new());
static ASIDE: Mutex<Vec<Aside>> = Mutex::new(Vec::new());
const STM_NODE: u64 = 0xffff_ffff_ffff;
/// Longer than any thread that can run is kept from it. Windows lets one run after some 4 seconds
/// even if others with a higher priority want every core.
const LINK_READ: Duration = Duration::from_secs(10);

impl Aside {
    /// The pages that belong to these objects alone.
    fn pages(&self) -> (usize, usize) {
        (self.from.next_multiple_of(0x1000), self.end & !0xfff)
    }

    fn word(&self, at: usize, i: usize) -> u64 {
        if i == 3 && self.inner {
            at as u64 + 0x40
        } else {
            0
        }
    }

    /// Whether the object is as the engine made it when it started.
    unsafe fn untouched(&self, at: usize) -> bool {
        (1..self.size / 8).all(|i| unsafe { *(at as *const u64).add(i) } == self.word(at, i))
    }
}

/// Take a list whole: its first object and the last, whose link is 0.
unsafe fn take_list(list: &AtomicU64) -> Option<usize> {
    list.try_update(AcqRel, Acquire, |head| {
        (head & STM_NODE != 0).then_some((head & !STM_NODE).wrapping_add(STM_NODE + 1))
    })
    .ok()
    .map(|head| (head & STM_NODE) as usize)
}

unsafe fn put_list(list: &AtomicU64, first: usize, last: usize) {
    let last = last as *mut u64;
    list.update(AcqRel, Acquire, |head| unsafe {
        *last = *last & !STM_NODE | head & STM_NODE;
        head & !STM_NODE | first as u64
    });
}

/// The scheduler makes all its objects when it starts, for 1,024 threads and 16,384 tasks, 7.7 MB.
/// A game has some fifty of the one and a few hundred of the other. A list gives what came back last,
/// so the rest of it never had a use. Nobody can know such an object but for the first, which was
/// the list's head when everything above it was taken: that one stays.
fn trim_pool(pool: usize, [apart, first]: [usize; 2]) {
    use windows_sys::Win32::System::Memory::{MEM_DECOMMIT, VirtualFree};
    if STM_TAKE.load(Acquire) == 0 {
        return;
    }
    let started = Instant::now();
    let mut aside = ASIDE.lock().unwrap();
    let mut back = 0;
    // SAFETY: see `trim_stacks`. `stm_take_hook` waits for the lock before it calls a list empty.
    unsafe {
        let groups = *((pool + 8) as *const usize);
        // Each group has 32 lists, and its first objects lie behind them.
        for at in 0..16 * 32 {
            let list = groups + at / 32 * apart + first + at % 32 * 8;
            let head = &*(list as *const AtomicU64);
            let near = |at: usize| (groups..groups + 16 * apart).contains(&at);
            if !near((head.load(Acquire) & STM_NODE) as usize)
                || aside.iter().any(|a| a.list == list)
            {
                continue;
            }
            let Some(top) = take_list(head) else { continue };
            let next = |at: usize| (*(at as *const u64) & STM_NODE) as usize;
            // The last objects of the list that follow each other in memory.
            let (mut last, mut from, mut size) = (top, top, 0);
            while next(last) != 0 {
                let step = next(last).wrapping_sub(last);
                if step != size {
                    (from, size) = (last, step);
                }
                last = next(last);
            }
            let mut rest = Aside {
                list,
                power: at as u32 % 32,
                from,
                end: last.wrapping_add(size),
                size,
                inner: size > 0x20 && size < apart && *(last as *const u64).add(3) != 0,
            };
            if size.wrapping_sub(16) < apart && near(last) {
                let mut from = rest.end;
                while from > rest.from && rest.untouched(from - size) {
                    from -= size;
                }
                // What lies on a page that something else needs stays in the list too.
                let page = (from + size).next_multiple_of(0x1000);
                rest.from = from + (page - from) / size * size;
                let (low, high) = rest.pages();
                if rest.from < rest.end && low < high {
                    last = rest.from - size;
                    *(last as *mut u64) &= !STM_NODE;
                    if VirtualFree(low as _, high - low, MEM_DECOMMIT) != 0 {
                        back += high - low;
                        aside.push(rest);
                    } else {
                        put_list(head, rest.from, rest.end - size);
                    }
                }
            }
            put_list(head, top, last);
        }
    }
    if back != 0 {
        line(format_args!(
            "pool: {} KB back from {} lists, {:?}",
            back >> 10,
            aside.len(),
            started.elapsed()
        ));
    }
}

unsafe extern "C" fn stm_take_hook(pool: usize, size: usize) -> usize {
    // SAFETY: the engine's own function with its own arguments.
    unsafe {
        let take: unsafe extern "C" fn(usize, usize) -> usize =
            std::mem::transmute(STM_TAKE.load(Relaxed));
        match take(pool, size) {
            0 if size == FIBER_STACK => make_fiber(pool),
            0 => refill_pool(size, || take(pool, size)),
            object => object,
        }
    }
}

/// An unused fiber as the allocator would have made it, but for the size.
unsafe fn make_fiber(pool: usize) -> usize {
    let Some(stack) = crate::task::Stack::new(FIBER_STACK) else {
        return 0;
    };
    let fiber = stack.top - 0x80;
    // SAFETY: new memory, and the pool's count of what its stacks have.
    unsafe {
        *((fiber + 0x28) as *mut usize) = stack.end;
        *((fiber + 0x30) as *mut usize) = FIBER_STACK - 0x80;
        *((fiber + 0x70) as *mut usize) = pool;
        (*(pool as *const AtomicUsize)).fetch_add(FIBER_STACK, Relaxed);
    }
    fiber
}

/// All lists of this size are empty: bring back the objects of one that were set aside.
#[cold]
unsafe fn refill_pool(size: usize, take: impl Fn() -> usize) -> usize {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, PAGE_READWRITE, VirtualAlloc};
    let mut aside = ASIDE.lock().unwrap();
    loop {
        let object = take();
        let Some(i) = aside.iter().position(|a| a.power == size.ilog2()) else {
            return object;
        };
        if object != 0 {
            return object;
        }
        let a = &aside[i];
        let (low, high) = a.pages();
        // SAFETY: nobody else has these objects, and they get what `untouched` found in them.
        unsafe {
            if VirtualAlloc(low as _, high - low, MEM_COMMIT, PAGE_READWRITE).is_null() {
                return 0;
            }
            for at in (a.from..a.end).step_by(a.size) {
                let next = at + a.size;
                *(at as *mut u64) = if next < a.end { next as u64 } else { 0 };
                if a.inner {
                    *(at as *mut u64).add(3) = a.word(at, 3);
                }
            }
            put_list(&*(a.list as *const AtomicU64), a.from, a.end - a.size);
        }
        line(format_args!(
            "pool: {} KB again for {size}",
            (high - low) >> 10
        ));
        aside.swap_remove(i);
    }
}

fn release_retired_stacks(left: &mut Vec<(usize, usize, Duration)>) -> usize {
    let before = left.len();
    let now = awake();
    let pool = STM_POOL.load(Acquire);
    // SAFETY: the pool stays, and only stacks past the reader delay can leave.
    left.retain(|&(fiber, size, at)| {
        now - at < LINK_READ || !unsafe { release_stack(pool, fiber, size) }
    });
    before - left.len()
}

/// Take surplus fibers from the scheduler's lists and return the pages the remaining spares grew by.
///
/// The memory of a fiber that leaves has to stay readable for a while. A fiber also hangs in the
/// lists of what is ready and of what waits for a lock, an event or a timer. A thread that takes one
/// there reads the head and then the link in it. If it's held up in between, the fiber can run, end
/// and get here first. The thread's compare-exchange fails then, but only after it read the link.
pub fn trim_stacks() {
    let pool = STM_POOL.load(Acquire);
    let (Some(&[apart, first]), true) = (STM_LISTS.get(), pool != 0) else {
        return;
    };
    trim_pool(pool, [apart, first]);
    let started = Instant::now();
    let sizes = STM_SIZES.load(Acquire);
    let (mut stacks, mut back) = (0, 0);
    let mut left = LEFT.lock().unwrap();
    let released = release_retired_stacks(&mut left);
    // SAFETY: the pool stays as long as the engine. Taking a list changes its tag above
    // the low 48 bits, so a concurrent pop that saw the old head must retry.
    unsafe {
        let groups = *((pool + 8) as *const usize);
        for at in 0..16 * usize::BITS as usize {
            let (group, power) = (at / 64, at % 64);
            if sizes >> power & 1 == 0 {
                continue;
            }
            let list = &*((groups + group * apart + first + power * 8) as *const AtomicU64);
            let Some(mut top) = take_list(list) else {
                continue;
            };
            // One spare per size and processor group stays.
            if power >= 16 {
                let now = awake();
                loop {
                    let next = (*(top as *const u64) & STM_NODE) as usize;
                    if next == 0 || !own_stack(pool, top, 1 << power) {
                        break;
                    }
                    back += trim_stack(top, true);
                    left.push((top, 1 << power, now));
                    top = next;
                }
            }
            let mut last = top;
            loop {
                stacks += 1;
                back += trim_stack(last, false);
                match *(last as *const u64) & STM_NODE {
                    0 => break,
                    next => last = next as usize,
                }
            }
            put_list(list, top, last);
        }
    }
    line(format_args!(
        "stacks: {} KB back, {stacks} stay, {} left, {released} released, {:?}",
        back >> 10,
        left.len(),
        started.elapsed()
    ));
}

/// Whether the fiber lies as the allocator puts it, in the last 128 bytes of its own reservation
/// from this pool.
///
/// # Safety
/// Nobody else has the fiber.
unsafe fn own_stack(pool: usize, fiber: usize, size: usize) -> bool {
    unsafe {
        *((fiber + 0x28) as *const usize) + size == fiber + 0x80
            && *((fiber + 0x70) as *const usize) == pool
    }
}

/// Release the reservation, which the allocator charged to the pool's first word.
///
/// # Safety
/// No thread can still use the fiber, not even its link, and `own_stack` was true.
unsafe fn release_stack(pool: usize, fiber: usize, size: usize) -> bool {
    use windows_sys::Win32::System::Memory::{MEM_RELEASE, VirtualFree};
    unsafe {
        let released = VirtualFree((fiber + 0x80 - size) as _, 0, MEM_RELEASE) != 0;
        if released {
            (*(pool as *const AtomicUsize)).fetch_sub(size, Relaxed);
        }
        released
    }
}

/// Return unused stack pages. Only a spare can run again and needs a guard.
///
/// # Safety
/// Nobody else can run the fiber. Its link can still be read.
unsafe fn trim_stack(fiber: usize, retired: bool) -> usize {
    use windows_sys::Win32::System::Memory::*;
    unsafe {
        let stack = *((fiber + 0x28) as *const usize);
        let mut low: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
        VirtualQuery(stack as _, &mut low, size_of_val(&low));
        let from = match low.State {
            _ if low.AllocationBase as usize != stack => return 0,
            MEM_RESERVE => stack + low.RegionSize,
            _ => stack,
        };
        if retired {
            // Keep the entire page with the fiber and its link until LINK_READ.
            let bytes = (fiber & !0xfff) - from;
            return if bytes != 0 && VirtualFree(from as _, bytes, MEM_DECOMMIT) != 0 {
                bytes
            } else {
                0
            };
        }
        let guard = fiber + 0x80 - INIT_COMMIT - 0x1000;
        if from < guard {
            // What the last task left on this page would stay in memory with the guard.
            DiscardVirtualMemory(guard as _, 0x1000);
        }
        guard_stack(from, guard)
    }
}

/// Put the guard on a page the fiber already owns. Giving that page up first would
/// leave the stack without a guard if Windows refused to commit it again.
///
/// # Safety
/// The fiber is unused and owns the stack from `from` through the guard page.
unsafe fn guard_stack(from: usize, guard: usize) -> usize {
    use windows_sys::Win32::System::Memory::*;
    let mut old = 0;
    unsafe {
        if from >= guard
            || VirtualProtect(guard as _, 0x1000, PAGE_READWRITE | PAGE_GUARD, &mut old) == 0
        {
            return 0;
        }
        if VirtualFree(from as _, guard - from, MEM_DECOMMIT) == 0 {
            VirtualProtect(guard as _, 0x1000, old, &mut old);
            return 0;
        }
        guard - from
    }
}

fn install_lazy_stm_stacks(base: usize, rules: &Rules) {
    let n = rules.stm_stack_prologue as usize;
    if rules.stm_stack_alloc == 0
        || !(14..=32).contains(&n)
        || VIRTUAL_PROTECT.load(Acquire) == 0
        || !Speed::LazyStacks.on()
    {
        return;
    }
    let hook = stm_stack_alloc_hook as *const () as usize;
    // SAFETY: a function of the mapped host image and its prologue, per the manifest.
    unsafe {
        detour(
            base + rules.stm_stack_alloc as usize,
            n,
            hook,
            &STM_ALLOC_TRAMP,
        );
    }
    STM_LAZY_READY.store(true, Release);
    if rules.stm_stack_lists[0] != 0 {
        let _ = STM_LISTS.set(rules.stm_stack_lists.map(|at| at as usize));
        let [take, prologue] = rules.stm_take.map(|n| n as usize);
        if take != 0 && Speed::TaskPool.on() {
            let hook = stm_take_hook as *const () as usize;
            // SAFETY: as above.
            unsafe { detour(base + take, prologue, hook, &STM_TAKE) };
        }
    }
    line(format_args!(
        "frame: lazy STM stacks enabled ({:#x}, +{n}B)",
        rules.stm_stack_alloc
    ));
}

/// Send calls of `target` to `hook`; `original` receives a copy of its first `n` bytes, at least
/// 14 and position-independent, that continues behind them.
///
/// # Safety
/// `target` is a host function no thread is running.
pub(crate) unsafe fn detour(target: usize, n: usize, hook: usize, original: &AtomicUsize) {
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::*;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let tramp = unsafe {
        VirtualAlloc(
            std::ptr::null(),
            64,
            MEM_RESERVE | MEM_COMMIT,
            PAGE_EXECUTE_READWRITE,
        )
    } as *mut u8;
    if tramp.is_null() {
        trace::fault(code::MANIFEST, "no memory for a detour");
    }
    let mut old = 0;
    let mut detour = [0x90u8; 32];
    detour[..6].copy_from_slice(&[0xff, 0x25, 0, 0, 0, 0]);
    detour[6..14].copy_from_slice(&hook.to_le_bytes());
    unsafe {
        std::ptr::copy_nonoverlapping(target as *const u8, tramp, n);
        std::ptr::copy_nonoverlapping([0xff, 0x25, 0, 0, 0, 0].as_ptr(), tramp.add(n), 6);
        std::ptr::copy_nonoverlapping((target + n).to_le_bytes().as_ptr(), tramp.add(n + 6), 8);
        VirtualProtect(tramp.cast(), 64, PAGE_EXECUTE_READ, &mut old);
        FlushInstructionCache(GetCurrentProcess(), tramp.cast(), n + 14);
        original.store(tramp as usize, Release);
        if VirtualProtect(target as _, n, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            trace::fault(code::MANIFEST, "VirtualProtect on a detour failed");
        }
        std::ptr::copy_nonoverlapping(detour.as_ptr(), target as *mut u8, n);
        VirtualProtect(target as _, n, old, &mut old);
        FlushInstructionCache(GetCurrentProcess(), target as _, n);
    }
}

/// `jmp to`, from anywhere.
fn jump(to: usize) -> [u8; 14] {
    let mut code = [0; 14];
    code[..2].copy_from_slice(&[0xFF, 0x25]);
    code[6..].copy_from_slice(&to.to_le_bytes());
    code
}

/// Put `code` where a near call or jump of the host image at `base` reaches it, 2 GiB at most.
/// It is packed into pages close below the image instead of reserving 64 KiB for each.
fn near(base: usize, code: &[u8]) -> Option<usize> {
    use windows_sys::Win32::System::Memory::*;
    const PAGE: usize = 4096;
    static FREE: Mutex<usize> = Mutex::new(0);
    let mut free = FREE.lock().unwrap();
    if free.next_multiple_of(PAGE) - *free < code.len() {
        *free = (1..0x4000).find_map(|n| {
            let near = (base & !0xFFFF).checked_sub(n << 16)?;
            let kind = MEM_RESERVE | MEM_COMMIT;
            // SAFETY: a new page of our own.
            let page = unsafe { VirtualAlloc(near as _, PAGE, kind, PAGE_EXECUTE_READ) };
            (!page.is_null()).then_some(page as usize)
        })?;
    }
    let at = *free;
    // SAFETY: nothing uses this part of our page yet.
    if !unsafe { crate::net::patch_code(at, code) } {
        trace::fault(code::MANIFEST, "VirtualProtect on a call stub failed");
    }
    *free = (at + code.len()).next_multiple_of(16);
    Some(at)
}

/// What the near call at `at` calls.
pub(crate) unsafe fn called(at: usize) -> Option<usize> {
    // SAFETY: a call has five bytes.
    unsafe {
        (*(at as *const u8) == 0xE8).then(|| {
            let far = ((at + 1) as *const i32).read_unaligned();
            (at + 5).wrapping_add_signed(far as isize)
        })
    }
}

/// Send the one near call at `at` to `hook`; `original` is what it called.
///
/// # Safety
/// `at` is a call in the host image at `base` that no thread is about to run.
pub(crate) unsafe fn redirect_call(base: usize, at: usize, hook: usize, original: &AtomicUsize) {
    static STUBS: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());
    let mut stubs = STUBS.lock().unwrap();
    let there = stubs.iter().find(|s| s.0 == hook).map(|s| s.1);
    let ours = || {
        // SAFETY: as the caller says.
        let called = unsafe { called(at) }?;
        Some((called, there.or_else(|| near(base, &jump(hook)))?))
    };
    let Some((called, stub)) = ours() else {
        return line(format_args!("frame: the call at {at:#x} stays as it is"));
    };
    original.store(called, Release);
    if there.is_none() {
        stubs.push((hook, stub));
    }
    let relative = (stub as isize - (at + 5) as isize) as i32;
    // SAFETY: as the caller says.
    if !unsafe { crate::net::patch_code(at + 1, &relative.to_le_bytes()) } {
        trace::fault(code::MANIFEST, "VirtualProtect on a call failed");
    }
}

/// `redirect_call` for `calls` of one function in code that has to stay as it is in the file:
/// `rbx` calls some of the engine's functions only if they do (see docs/building.md). What they
/// call begins with a jump instead, to code that knows them by where they return to. `n` is the
/// length of the first instructions there, at least 5 bytes and position-independent.
///
/// # Safety
/// `calls` are in the host image at `base`, and no thread is running what they call.
pub(crate) unsafe fn redirect_from(
    base: usize,
    calls: &[usize],
    n: usize,
    hook: usize,
    original: &AtomicUsize,
) {
    // SAFETY: as the caller says, here and below.
    let target = unsafe { called(calls[0]) };
    let Some(target) = target.filter(|_| calls.iter().all(|&at| unsafe { called(at) } == target))
    else {
        return line(format_args!(
            "frame: the calls at {calls:x?} stay as they are"
        ));
    };
    let mut code = Vec::new();
    for at in calls {
        code.extend([0x49, 0xBA]); // mov r10, what is behind the call
        code.extend((at + 5).to_le_bytes());
        code.extend([0x4C, 0x39, 0x14, 0x24]); // cmp [rsp], r10
        code.extend([0x75, 14]); // jne over the jump
        code.extend(jump(hook));
    }
    // SAFETY: as the caller says.
    unsafe { begin_with(base, target, n, code, original) };
}

/// `detour` for a function that has only `n` bytes, at least 5, of position-independent instructions first.
///
/// # Safety
/// `target` is in the host image at `base`, and no thread is running it.
pub(crate) unsafe fn detour_near(
    base: usize,
    target: usize,
    n: usize,
    hook: usize,
    original: &AtomicUsize,
) {
    // SAFETY: as the caller says.
    unsafe { begin_with(base, target, n, jump(hook).into(), original) };
}

/// Let `target` begin with `code`. Behind that come its own first `n` bytes and the way back, `original`.
///
/// # Safety
/// As for `detour_near`.
unsafe fn begin_with(
    base: usize,
    target: usize,
    n: usize,
    mut code: Vec<u8>,
    original: &AtomicUsize,
) {
    let own = code.len();
    // SAFETY: as the caller says, here and below.
    code.extend(unsafe { std::slice::from_raw_parts(target as *const u8, n) });
    code.extend(jump(target + n));
    let Some(stub) = near(base, &code) else {
        return line(format_args!("frame: {target:#x} stays as it is"));
    };
    original.store(stub + own, Release);
    let mut start = vec![0x90; n];
    start[0] = 0xE9;
    start[1..5].copy_from_slice(&((stub as isize - (target + 5) as isize) as i32).to_le_bytes());
    if !unsafe { crate::net::patch_code(target, &start) } {
        trace::fault(code::MANIFEST, "VirtualProtect on a function failed");
    }
}

/// Send calls of `target`, a jump with padding up to 14 bytes, to `hook`; `original` is where it went.
///
/// # Safety
/// `target` is code of the host that no thread is running.
unsafe fn stub(target: usize, hook: usize, original: &AtomicUsize) -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut old = 0;
    unsafe {
        let [0xE9, a, b, c, d, padding @ ..] = *(target as *const [u8; 14]) else {
            return false;
        };
        if padding != [0xCC; 9]
            || VirtualProtect(target as _, 14, PAGE_EXECUTE_READWRITE, &mut old) == 0
        {
            return false;
        }
        original.store(
            (target + 5).wrapping_add_signed(i32::from_le_bytes([a, b, c, d]) as isize),
            Release,
        );
        (target as *mut [u8; 6]).write([0xFF, 0x25, 0, 0, 0, 0]);
        ((target + 6) as *mut [u8; 8]).write(hook.to_le_bytes());
        VirtualProtect(target as _, 14, old, &mut old);
        FlushInstructionCache(GetCurrentProcess(), target as _, 14);
    }
    true
}

/// Skips speculative Edit/post-Play `DataModelPatch.rbxm` preloading so `preloadEnabled` stays
/// false; Play DataModels still load `DataModelPatch.rbxm` synchronously on demand.
unsafe extern "C" fn skip_patch_preload(configurer: usize, _: *const core::ffi::c_void) {
    crate::patch::CONFIGURER.store(configurer, Release);
    crate::patch::check_at_once();
}

/// The engine's profiler takes the names of a test's start and stop although no group of it is on.
/// Nothing shows them then, and every thread that writes one keeps 8 MB for it, so an engine grows
/// with each test until all its threads have done so.
unsafe extern "C-unwind" fn label(
    kind: usize,
    value: usize,
    data: usize,
    bytes: usize,
    text: usize,
    id: usize,
) {
    // SAFETY: the profiler's state, per the manifest; the engine reads it here without a check too.
    unsafe {
        let state = *(PROFILER_STATE.load(Relaxed) as *const usize);
        if *((state + PROFILER_GROUPS.load(Relaxed)) as *const u64) != 0 {
            type Label = extern "C-unwind" fn(usize, usize, usize, usize, usize, usize);
            std::mem::transmute::<usize, Label>(LABEL.load(Acquire))(
                kind, value, data, bytes, text, id,
            );
        }
    }
}

pub fn install(base: usize, rules: &Rules) {
    TYPE_ADDRESS.store(base + rules.update_event_type as usize, Relaxed);
    if rules.patch_preload_slot != 0 && rules.patch_preload != 0 && Speed::PatchPreload.on() {
        let slot = (base + rules.patch_preload_slot as usize) as *mut usize;
        // SAFETY: aligned vtable slot inside the mapped host image, per the manifest.
        let held = unsafe { slot.read_volatile() };
        if held != base + rules.patch_preload as usize {
            trace::fault(
                code::MANIFEST,
                &format!(
                    "patch_preload slot holds {:#x}, manifest expects {:#x}",
                    held.wrapping_sub(base),
                    rules.patch_preload
                ),
            );
        }
        let mut old = 0;
        // SAFETY: one pointer slot in `.rdata`; page protection is restored immediately.
        unsafe {
            use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
            if VirtualProtect(slot as _, 8, PAGE_READWRITE, &mut old) == 0 {
                trace::fault(
                    code::MANIFEST,
                    "VirtualProtect on patch_preload slot failed",
                );
            }
            slot.write_volatile(skip_patch_preload as *const () as usize);
            VirtualProtect(slot as _, 8, old, &mut old);
        }
        line(format_args!(
            "frame: DataModelPatch preload vtable slot {:#x} disabled",
            rules.patch_preload_slot
        ));
    }
    crate::patch::install(base, rules);
    crate::texts::install(base, rules.studio_text);
    crate::content::install(base, rules.content);
    crate::pools::install(base, &rules.pools);
    crate::unknown::install(base, &rules.unknown);
    crate::gui_events::install(base, &rules.gui_events);
    if rules.patch_check[0] != 0 {
        let _ = crate::patch::CHECK.set(rules.patch_check.map(|rva| base + rva as usize));
    }
    crate::play_place::install(base, rules.place_write, rules.place_stream);
    install_throttle(base, rules);
    crate::closing::install(base, rules);
    crate::models::install(base, rules.noted_models);
    crate::reopened::install(base, rules.new_document);
    crate::plugin_settings::install(base, rules.settings_queue);
    crate::packages::install(base, rules.package_version);
    crate::forget::install(base, rules);
    crate::pictures::install(base, rules.picture_retry);
    install_plugin_buttons(base, rules);
    install_job_steps(base, rules);
    install_world_step(base, rules.world_step);
    crate::beat::install(base, rules.beat);
    install_lazy_stm_stacks(base, rules);
    install_lazy_sdl_init(base, rules);
    // SAFETY: a stub of the mapped host image, per the manifest; nobody has joined yet.
    if rules.join_enum != 0
        && unsafe {
            stub(
                base + rules.join_enum as usize,
                join_enum as *const () as usize,
                &JOIN_ENUM,
            )
        }
    {
        line(format_args!("frame: owner of a joined place checked"));
    }
    if rules.count_flag[0] != 0 && crate::headless::no_shell() && Speed::FlagHeap.on() {
        crate::holes::group_flags(base, rules.count_flag, rules.unknown.entry);
    }
    if crate::headless::no_shell() && Speed::KeptHeap.on() {
        crate::holes::group_kept(base, rules);
    }
    if crate::headless::no_shell() {
        crate::touch::install(base, &rules.touch_clock);
    }
    // SAFETY: Studio's own code has not begun.
    unsafe {
        crate::counters::install(
            base,
            rules.start_counters,
            rules.counters_answered,
            rules.user_agent,
        )
    };
    // SAFETY: Studio reads no place yet.
    unsafe { crate::shapes::install(base, &rules.shapes) };
    let p = &rules.profiler;
    PROFILER_STATE.store(base + p.state as usize, Relaxed);
    if let Some(idle) = p.idle
        && crate::headless::no_shell()
        && Speed::ProfilerBuffers.on()
    {
        let _ = PROFILER_IDLE.set(idle.map(|rva| base + rva as usize));
    }
    if p.label != 0 && Speed::ProfilerLabels.on() {
        PROFILER_GROUPS.store(p.groups as usize, Relaxed);
        // SAFETY: a function of the mapped host image and its prologue, per the manifest; the
        // engine has not run it yet.
        unsafe {
            detour(
                base + p.label as usize,
                p.label_prologue.into(),
                label as *const () as usize,
                &LABEL,
            )
        };
    }
    let [apply, prologue] = rules.theme.map(|n| n as usize);
    if apply != 0 {
        let hook = apply_theme as *const () as usize;
        // SAFETY: as above.
        unsafe { detour(base + apply, prologue, hook, &APPLY_THEME) };
    }
    let [keys, prologue] = rules.camera_keys.map(|n| n as usize);
    if keys != 0 && !crate::headless::no_shell() {
        let hook = camera_keys as *const () as usize;
        // SAFETY: as above.
        unsafe { detour(base + keys, prologue, hook, &CAMERA_KEYS) };
    }
    // Nobody sees that border. A place that is being closed still paints it when the theme changes,
    // for one in another window of Studio, on a frame that is gone: that ended the engine.
    if rules.view_border != 0 {
        // SAFETY: the entry of a function without a result, per the manifest.
        unsafe { crate::net::patch_code(base + rules.view_border as usize, &[0xc3]) };
    }
    if rules.view_cursor != 0 && crate::headless::no_shell() {
        // SAFETY: prep identifies the void function that sets the hidden widget's
        // native cursor. Mouse.Icon and its asset load happen before this call.
        unsafe { crate::net::patch_code(base + rules.view_cursor as usize, &[0xc3]) };
    }
    if rules.diagnostics_view != 0 && crate::headless::no_shell() && Speed::DiagnosticsView.on() {
        // SAFETY: prep found the short JE past the Stats lookup. Take its empty-tree path
        // so the hidden Qt view builds no rows or subscriptions. Stats itself stays live.
        unsafe { crate::net::patch_code(base + rules.diagnostics_view as usize, &[0xeb]) };
    }
    // Closing a place can cancel the Lighting task without giving it either an error or
    // a value. Studio would read that missing value and end the process.
    let [at, skip] = rules.lighting_result;
    if at != 0 {
        // SAFETY: prep matched the jump to the invalid access and the task's own return.
        unsafe { crate::net::patch_code(base + at as usize, &skip.to_le_bytes()) };
    }
    let [push, prologue] = rules.push_arguments.map(|n| n as usize);
    if push != 0 {
        let hook = push_arguments as *const () as usize;
        // SAFETY: a function of the mapped host image and its prologue, per the manifest.
        unsafe { detour(base + push, prologue, hook, &PUSH_ARGUMENTS) };
    }
    let [tasks, prologue] = rules.place_tasks.map(|n| n as usize);
    if tasks != 0 {
        let hook = place_tasks as *const () as usize;
        // SAFETY: as above.
        unsafe { detour(base + tasks, prologue, hook, &PLACE_TASKS) };
    }
    let [slot, watches] = rules.file_watch.map(|n| n as usize);
    if slot != 0 {
        WATCHES.store(watches, Relaxed);
        let ours = file_watch as *const () as usize;
        // SAFETY: a slot of a vtable of the mapped host image, per the manifest.
        unsafe { replace_slots(base + slot, [ours], &FILE_WATCH) };
    }
    let [build, prologue, started] = rules.patch_build.map(|n| n as usize);
    if build != 0 {
        PATCH_STARTED.store(started, Relaxed);
        let hook = patch_build as *const () as usize;
        // SAFETY: a function of the mapped host image and its prologue, per the manifest.
        unsafe { detour(base + build, prologue, hook, &PATCH_BUILD) };
    }
    let [end, prologue, parts] = rules.move_end.map(|n| n as usize);
    if end != 0 {
        MOVED_PARTS.store(parts, Relaxed);
        let hook = move_end as *const () as usize;
        // SAFETY: a function of the mapped host image and its prologue, per the manifest.
        unsafe { detour(base + end, prologue, hook, &MOVE_END) };
    }
    let s = rules.settings;
    if s.copy != 0 && SETTINGS.set((base, s)).is_ok() {
        let copy = settings_copy as *const () as usize;
        let answered = settings_answered as *const () as usize;
        // SAFETY: the two-byte branch, the call with the user, and the copy's prologue are
        // identified together in this image by renium-prep.
        unsafe {
            detour(
                base + s.copy as usize,
                s.copy_prologue.into(),
                copy,
                &SETTINGS_COPY,
            );
            redirect_call(
                base,
                base + s.answered as usize,
                answered,
                &SETTINGS_ANSWERED,
            );
            crate::net::patch_code(base + s.pending as usize, &[0x90; 2]);
        }
    }
    crate::spare::install_hulls(base, &rules.hulls);
    crate::spare::install_moves(base, rules.move_calls);
    crate::spare::install_events(base, rules.event_calls);
    crate::spare::install_checks(base, rules);
    if crate::headless::no_shell() {
        crate::luau::stands::install(base, rules.debugger_pause);
    }
    crate::spare::install_changes(base, rules.property_calls, rules.child_signal);
    crate::headless::install(base, &rules.headless);
}

static SETTINGS: OnceLock<(usize, Settings)> = OnceLock::new();
static SETTINGS_ANSWERED: AtomicUsize = AtomicUsize::new(0);
static SETTINGS_COPY: AtomicUsize = AtomicUsize::new(0);

/// A test has already copied its player by the time Studio would wait for the account.
/// A late answer can only help the next test. Keep it when Studio signals its arrival.
unsafe extern "C-unwind" fn settings_answered(user: usize) {
    let _ours = crate::trace::Ours;
    // SAFETY: the answer calls the user's signal with this user after storing the settings.
    unsafe {
        remember_settings(user, true);
        let fire: unsafe extern "C-unwind" fn(usize) =
            std::mem::transmute(SETTINGS_ANSWERED.load(Acquire));
        fire(user);
    }
}

/// A test takes what is known of the user, for its player.
unsafe extern "C-unwind" fn settings_copy(user: usize, to: usize) -> usize {
    let _ours = crate::trace::Ours;
    // SAFETY: the engine's user, and the detour's copy of the function.
    unsafe {
        remember_settings(user, false);
        let copy: unsafe extern "C-unwind" fn(usize, usize) -> usize =
            std::mem::transmute(SETTINGS_COPY.load(Relaxed));
        copy(user, to)
    }
}

/// Note what the settings said of the user, or give the user what they said last time while Roblox has
/// not said it: a refused answer says nothing. For each account the file has the user's number, the day
/// and those bytes, of which the first eight are the age of the account in days.
unsafe fn remember_settings(user: usize, answered: bool) {
    let (base, s) = *SETTINGS.get().expect("the hook has its numbers");
    // SAFETY: the first field of the user's settings is the account age in days.
    let has_age = unsafe { *((user + s.age as usize) as *const i64) > 0 };
    // Save only a real answer. A test needs the file only if Studio still lacks the age.
    if has_age != answered {
        return;
    }
    let Some(folder) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let folder = std::path::PathBuf::from(folder).join("ReniumStudio");
    let file = folder.join("account");
    let mut all = std::fs::read(&file).unwrap_or_default();
    let today = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
    let today = today.as_secs() as i64 / 86_400;
    let number = |b: &[u8]| i64::from_le_bytes(b.try_into().unwrap());
    // SAFETY: the engine's user, whose fields these are per the manifest. The engine writes them the
    // same way.
    unsafe {
        let id: unsafe extern "C" fn(usize) -> i64 = std::mem::transmute(base + s.id as usize);
        let whose = id(user).to_le_bytes();
        let size = (s.known - s.age) as usize;
        let now = std::slice::from_raw_parts_mut((user + s.age as usize) as *mut u8, size);
        // Another Studio can keep another number of bytes.
        if all.len() % (16 + size) != 0 {
            all.clear();
        }
        let last = all.chunks_exact_mut(16 + size).find(|l| l[..8] == whose);
        if answered {
            let new = [&whose, &today.to_le_bytes(), &*now].concat();
            match last {
                Some(last) if *last == new => return,
                Some(last) => last.copy_from_slice(&new),
                None => all.extend(new),
            }
            let _ = std::fs::create_dir_all(&folder).and_then(|()| std::fs::write(&file, all));
        } else if let Some(last) = last {
            let age = number(&last[16..24]) + today - number(&last[8..16]);
            now[8..].copy_from_slice(&last[24..]);
            now[..8].copy_from_slice(&age.to_le_bytes());
            AtomicBool::from_ptr((user + s.known as usize) as *mut bool).store(true, Release);
            line(format_args!(
                "frame: the settings of the account are from last time"
            ));
        }
    }
}

static CAMERA_KEYS: AtomicUsize = AtomicUsize::new(0);

/// The shell moves the Edit camera itself. Its plugins still hear the keys.
/// Headless leaves the keys and the camera to Studio.
unsafe extern "C-unwind" fn camera_keys(keyboard: usize, held: usize) {
    let _ours = crate::trace::Ours;
    if crate::luau::play_state() != renium_ipc::PlayState::Stopped {
        // SAFETY: the detour's copy of the engine's function with its own arguments.
        unsafe {
            let look: unsafe extern "C-unwind" fn(usize, usize) =
                std::mem::transmute(CAMERA_KEYS.load(Relaxed));
            look(keyboard, held);
        }
    }
}

static PUSH_ARGUMENTS: AtomicUsize = AtomicUsize::new(0);

/// A method that takes any number of arguments has no list at all when a script gives none. Some of
/// the engine's callers look for that and push nothing. `Chat:InvokeChatCallback` does not, which ended
/// the engine.
unsafe extern "C-unwind" fn push_arguments(list: usize, state: usize) -> i32 {
    if list == 0 {
        return 0;
    }
    // SAFETY: the detour's copy of the engine's function with its own arguments.
    unsafe {
        let push: unsafe extern "C-unwind" fn(usize, usize) -> i32 =
            std::mem::transmute(PUSH_ARGUMENTS.load(Relaxed));
        push(list, state)
    }
}

static PLACE_TASKS: AtomicUsize = AtomicUsize::new(0);

/// A task of a place tells a script what it asked to hear, for example that stored data has been read.
/// If the script is gone by then, as after a Stop, Studio throws where nobody catches it, which ended
/// the engine. That task is over then, and those behind it follow.
unsafe extern "C-unwind" fn place_tasks(job: usize) {
    extern "C" fn script_gone() -> bool {
        crate::task::says("Script that implemented this callback has been destroyed while calling ")
    }
    // SAFETY: the detour's copy of the engine's function with its own argument, which takes each task
    // out of the list before it runs it.
    unsafe {
        let run: unsafe extern "C-unwind" fn(usize) =
            std::mem::transmute(PLACE_TASKS.load(Relaxed));
        while crate::task::told_when(script_gone, || run(job)).is_err() {}
    }
}

static WATCHES: AtomicUsize = AtomicUsize::new(0);
static FILE_WATCH: [AtomicUsize; 1] = [AtomicUsize::new(0)];

/// A script that asks for the service `PatchBundlerFileWatch` has it watch the files of Roblox's own
/// interface. For that it makes a service that only Roblox's staff may have, whose error ended the
/// engine: none may leave the place where a service hears of its DataModel. It believes that it
/// watches already.
unsafe extern "C-unwind" fn file_watch(service: usize, old: usize, new: usize) {
    // SAFETY: the engine's own service and function with its own arguments.
    unsafe {
        let flag = (service + WATCHES.load(Relaxed)) as *const AtomicBool;
        if old == 0 {
            (*flag).store(true, Release);
        }
        let hear: unsafe extern "C-unwind" fn(usize, usize, usize) =
            std::mem::transmute(FILE_WATCH[0].load(Relaxed));
        hear(service, old, new);
    }
}

static PATCH_STARTED: AtomicUsize = AtomicUsize::new(0);
static PATCH_BUILD: AtomicUsize = AtomicUsize::new(0);

/// Before it writes a place, Studio lets the service `IncrementalPatchBuilder` build what is left.
/// Only a command line of Roblox's own starts that service. One that a script asked for has nothing
/// to build into, which ended the engine at the next save.
unsafe extern "C-unwind" fn patch_build(builder: usize) {
    // SAFETY: the detour's copy of the engine's function with its own argument.
    unsafe {
        let started = (builder + PATCH_STARTED.load(Relaxed)) as *const AtomicBool;
        if (*started).load(Acquire) {
            let build: unsafe extern "C-unwind" fn(usize) =
                std::mem::transmute(PATCH_BUILD.load(Relaxed));
            build(builder);
        }
    }
}

static MOVED_PARTS: AtomicUsize = AtomicUsize::new(0);
static MOVE_END: AtomicUsize = AtomicUsize::new(0);

/// `WorldRoot:IKMoveTo` takes only parts into its move that are in the world, and moves nothing if
/// there is none. Its end reads the first part all the same, and with a list that never had one that
/// ended the engine. It does look whether there is anything in that place.
unsafe extern "C-unwind" fn move_end(moves: usize) {
    static NONE: usize = 0;
    // SAFETY: the detour's copy of the engine's function with its own argument, whose list has its
    // start and its end here.
    unsafe {
        let parts = (moves + MOVED_PARTS.load(Relaxed)) as *mut [usize; 2];
        let empty = (*parts)[0] == 0;
        if empty {
            *parts = [&raw const NONE as usize; 2];
        }
        let end: unsafe extern "C-unwind" fn(usize) = std::mem::transmute(MOVE_END.load(Relaxed));
        end(moves);
        if empty {
            *parts = [0; 2];
        }
    }
}

static APPLY_THEME: AtomicUsize = AtomicUsize::new(0);

/// A script that sets Studio's theme runs on a thread of the engine's pool. Studio applies the theme
/// there, and its notice for it ends the process: only the main thread may show one.
unsafe extern "C-unwind" fn apply_theme(manager: usize, theme: usize, a: bool, b: bool) {
    let _ours = crate::trace::Ours;
    let apply = move || {
        // SAFETY: the detour's copy of the engine's function with its own arguments, which live as
        // long as the engine.
        unsafe {
            let apply: unsafe extern "C-unwind" fn(usize, usize, bool, bool) =
                std::mem::transmute(APPLY_THEME.load(Relaxed));
            apply(manager, theme, a, b)
        }
    };
    let _ = crate::qt::in_main(apply);
}

static SWITCH_BUTTON: AtomicUsize = AtomicUsize::new(0);
static BUTTON_ACTION: AtomicUsize = AtomicUsize::new(0);
/// The place's DataModel, and the actions of buttons that were on when a test took its stead.
static PLACE: Mutex<(u32, Vec<usize>)> = Mutex::new((0, Vec::new()));

type SwitchButton = unsafe extern "C-unwind" fn(*const usize, u32);

/// Studio switches a plugin's ribbon button off when the plugin has none in the DataModel that
/// comes to the front. The bundle leaves many plugins out, so nothing switched Material and the
/// constraints back on after a test, or in the next place that is opened: what was on in the place
/// is on there again. 0 stands for no place.
unsafe extern "C-unwind" fn switch_button(relay: *const usize, data_model: u32) {
    let _ours = crate::trace::Ours;
    // SAFETY: the engine's own call on its main thread, with an offset from its code.
    unsafe {
        let action = *((*relay + BUTTON_ACTION.load(Relaxed)) as *const usize);
        let action = std::mem::transmute::<usize, unsafe extern "C-unwind" fn(*const usize) -> usize>(
            action,
        )(relay);
        let on = crate::qt::action_state(action).is_ok_and(|s| s.1);
        std::mem::transmute::<usize, SwitchButton>(SWITCH_BUTTON.load(Relaxed))(relay, data_model);
        let mut place = PLACE.lock().unwrap();
        if crate::luau::play_state() == renium_ipc::PlayState::Stopped && data_model != 0 {
            place.0 = data_model;
        }
        if place.0 != data_model {
            if on {
                place.1.push(action);
            }
        } else if let Some(i) = place.1.iter().position(|&a| a == action) {
            place.1.swap_remove(i);
            drop(place);
            crate::qt::enable_action(action);
        }
    }
}

static THROTTLE: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
/// The copies of the place that a test runs: none, there, being destroyed after it, or being made.
static COPIES: AtomicU8 = AtomicU8::new(0);

type Throttle = unsafe extern "C-unwind" fn(usize, u32);

/// Kind 0 leaves the engine no DataModel to step and draw. Studio takes it when a test ends and
/// gives it back when both copies are destroyed, object by object on one thread: seconds in a big
/// place, in which nothing the person does there is answered. The copies share nothing with the
/// place, so it goes on.
unsafe extern "C-unwind" fn stop_picture(model: usize, kind: u32) {
    let _ours = crate::trace::Ours;
    let copies = |c| matches!(c, 1 | 3).then_some(2);
    if kind == 0 && COPIES.try_update(AcqRel, Relaxed, copies).is_ok() {
        return;
    }
    // SAFETY: the engine's own function and arguments.
    unsafe { std::mem::transmute::<usize, Throttle>(THROTTLE[0].load(Relaxed))(model, kind) }
}

unsafe extern "C-unwind" fn resume_picture(model: usize, kind: u32) {
    let _ours = crate::trace::Ours;
    if kind == 0 && COPIES.compare_exchange(2, 0, AcqRel, Relaxed).is_ok() {
        // Their scripts printed until now. Nobody is left to ask, and the engine rests only then.
        crate::luau::log::ended();
        return finish_play_close(!PLAY_CLOSING.load(Acquire));
    }
    // SAFETY: as above.
    unsafe { std::mem::transmute::<usize, Throttle>(THROTTLE[1].load(Relaxed))(model, kind) }
}

/// The engine's own two functions, if ours stand in front of them.
pub(crate) fn throttle() -> Option<[usize; 2]> {
    let own = THROTTLE.each_ref().map(|f| f.load(Relaxed));
    (own[0] != 0).then_some(own)
}

/// Studio began to start a test, which it may be told to end before it runs.
pub(crate) fn on_test_starting() {
    make_room();
    let made = 3 * u8::from(THROTTLE[0].load(Relaxed) != 0);
    let _ = COPIES.compare_exchange(0, made, AcqRel, Relaxed);
}

pub(crate) fn on_test_running() {
    crate::closing::on_test_running();
    COPIES.store((THROTTLE[0].load(Relaxed) != 0).into(), Release);
}

/// A test ended, and Studio has a copy of it left.
pub(crate) fn test_ending() -> bool {
    COPIES.load(Acquire) == 2
}

/// Studio has a copy of the place for a test, or makes one.
pub(crate) fn test_there() -> bool {
    COPIES.load(Acquire) != 0
}

/// The place closes, and with it a test.
pub(crate) fn on_place_closed() {
    let _ = COPIES.try_update(AcqRel, Relaxed, |c| matches!(c, 1 | 3).then_some(0));
}

static SKIP: [AtomicUsize; 1] = [AtomicUsize::new(0)];

/// In Edit the heartbeat can hold the DataModel lock at every render update.
/// If a script or a picture needs that step, let the writer finish and ask Studio again.
unsafe extern "C-unwind" fn skip_picture(model: usize, dm: usize) -> bool {
    let _ours = crate::trace::Ours;
    type Skip = extern "C-unwind" fn(usize, usize) -> bool;
    // SAFETY: the original virtual with the same live model and DataModel.
    let skip = unsafe { std::mem::transmute::<usize, Skip>(SKIP[0].load(Relaxed)) };
    let skipped = skip(model, dm);
    if skipped
        && dm == crate::luau::edit_data_model()
        && (working() || wanted() || crate::luau::serving_edit())
    {
        std::thread::sleep(Duration::from_millis(1));
        return skip(model, dm);
    }
    skipped
}

fn install_throttle(base: usize, rules: &Rules) {
    if rules.throttle == 0 {
        return;
    }
    if crate::headless::no_shell() {
        // SAFETY: RenderThrottleModel::shouldSkip immediately precedes push and pop.
        let slot = base + rules.throttle as usize - 8;
        unsafe { replace_slots(slot, [skip_picture as *const () as usize], &SKIP) };
    }
    if !Speed::EditAfterStop.on() {
        return;
    }
    let ours = [stop_picture as Throttle, resume_picture].map(|f| f as usize);
    // SAFETY: slots of the mapped host image, per the manifest.
    unsafe { replace_slots(base + rules.throttle as usize, ours, &THROTTLE) };
}

/// Put `ours` into neighbouring slots of a vtable and what was there into `theirs`.
///
/// # Safety
/// `slots` are vtable slots of the mapped host image.
pub(crate) unsafe fn replace_slots<const N: usize>(
    slots: usize,
    ours: [usize; N],
    theirs: &[AtomicUsize; N],
) {
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    let slots = slots as *mut [usize; N];
    let mut old = 0;
    unsafe {
        VirtualProtect(slots.cast(), 8 * N, PAGE_READWRITE, &mut old);
        for (was, at) in slots.replace(ours).into_iter().zip(theirs) {
            at.store(was, Relaxed);
        }
        VirtualProtect(slots.cast(), 8 * N, old, &mut old);
    }
}

fn install_plugin_buttons(base: usize, rules: &Rules) {
    let [slot, action] = rules.plugin_button.map(|n| n as usize);
    if slot == 0 {
        return;
    }
    let slot = (base + slot) as *mut usize;
    BUTTON_ACTION.store(action, Relaxed);
    let mut old = 0;
    // SAFETY: one aligned vtable slot of the mapped host image; its protection is restored.
    unsafe {
        use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
        SWITCH_BUTTON.store(slot.read_volatile(), Relaxed);
        if VirtualProtect(slot as _, 8, PAGE_READWRITE, &mut old) == 0 {
            trace::fault(
                code::MANIFEST,
                "VirtualProtect on plugin_button slot failed",
            );
        }
        slot.write_volatile(switch_button as *const () as usize);
        VirtualProtect(slot as _, 8, old, &mut old);
    }
}

static JOB_STEPS: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
static PHYSICS_MODEL: AtomicUsize = AtomicUsize::new(0);
/// When the engine last woke from a rest, on the bridge's clock.
static WOKE: AtomicU64 = AtomicU64::new(0);
/// It rests only between two steps for listeners.
static LISTENS: AtomicBool = AtomicBool::new(false);

/// The engine's rest is no time that passed for a job: a tween that begins in the first step would
/// start with all of it, and what a plugin moves with `Heartbeat` would jump. But listeners that
/// run in every step are told of it.
unsafe extern "C-unwind" fn job_step<const N: usize>(job: usize, stats: *mut [f64; 2]) -> u32 {
    // SAFETY: the engine's own call, with the seconds since the job's last step in its second field.
    unsafe {
        if N == 3 {
            let dm = *((job + PHYSICS_MODEL.load(Relaxed)) as *const usize);
            (*stats)[1] = crate::beat::frame_seconds(dm, (*stats)[1], false);
        } else if !LISTENS.load(Relaxed) {
            let awake = clock().saturating_sub(WOKE.load(Relaxed)) as f64 / 1000.;
            (*stats)[1] = (*stats)[1].min(awake + 1. / 60.);
        }
        if N == 0 {
            (*stats)[1] = crate::beat::whole(job, (*stats)[1]);
        }
        type Step = unsafe extern "C-unwind" fn(usize, *mut [f64; 2]) -> u32;
        std::mem::transmute::<usize, Step>(JOB_STEPS[N].load(Relaxed))(job, stats)
    }
}

/// Raises only `Heartbeat`, `seconds` after the last one.
///
/// # Safety
/// `job` is a live `HeartbeatTask`, whose DataModel this thread holds.
pub(crate) unsafe fn heartbeat(job: usize, seconds: f64) {
    type Step = unsafe extern "C-unwind" fn(usize, *mut [f64; 2]) -> u32;
    let step = JOB_STEPS[0].load(Relaxed);
    // SAFETY: as the caller says; the job reads only the second field.
    unsafe { std::mem::transmute::<usize, Step>(step)(job, &mut [0., seconds]) };
}

fn install_job_steps(base: usize, rules: &Rules) {
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    let steps = [job_step::<0>, job_step::<1>, job_step::<2>, job_step::<3>];
    let [physics, model] = rules.physics_job;
    PHYSICS_MODEL.store(model as usize, Relaxed);
    let slots = rules.job_steps.into_iter().chain([physics]);
    for ((slot, step), real) in slots.zip(steps).zip(&JOB_STEPS) {
        if slot == 0 {
            continue;
        }
        let slot = (base + slot as usize) as *mut usize;
        let mut old = 0;
        // SAFETY: one aligned vtable slot of the mapped host image; its protection is restored.
        unsafe {
            real.store(slot.read_volatile(), Relaxed);
            if VirtualProtect(slot as _, 8, PAGE_READWRITE, &mut old) == 0 {
                trace::fault(code::MANIFEST, "VirtualProtect on job_steps slot failed");
            }
            slot.write_volatile(step as *const () as usize);
            VirtualProtect(slot as _, 8, old, &mut old);
        }
    }
}

static WORLD_STEP: [AtomicUsize; 1] = [AtomicUsize::new(0)];
static WORLD_MODEL: AtomicUsize = AtomicUsize::new(0);

/// `StepPhysics` of a `WorldModel` only notes the step, and Studio makes one of them a frame. One
/// that has left the place by then has no `RunService`, which a step reads: the engine crashed there.
unsafe extern "C-unwind" fn world_step(
    world: usize,
    seconds: f32,
    parts: *mut [usize; 2],
    all: bool,
) {
    type Step = unsafe extern "C-unwind" fn(usize, f32, *mut [usize; 2], bool);
    // SAFETY: the engine's own call of its virtual function, which owns `parts`.
    unsafe {
        let model: unsafe extern "C-unwind" fn(usize) -> usize =
            std::mem::transmute(WORLD_MODEL.load(Relaxed));
        if model(world) == 0 {
            crate::release_shared((*parts)[1]);
            return;
        }
        std::mem::transmute::<usize, Step>(WORLD_STEP[0].load(Relaxed))(world, seconds, parts, all)
    }
}

fn install_world_step(base: usize, [slot, model]: [u32; 2]) {
    if slot != 0 {
        WORLD_MODEL.store(base + model as usize, Relaxed);
        let ours = world_step as *const () as usize;
        // SAFETY: a virtual function of the mapped host image, per the manifest.
        unsafe { replace_slots(base + slot as usize, [ours], &WORLD_STEP) };
    }
}

fn is_hid_gamepad_usage(usage_page: u16, usage: u16) -> bool {
    usage_page == 0x01 && matches!(usage, 0x04 | 0x05 | 0x08)
}

/// The Wine of linux/ has no service that knows the devices; there XInput finds the pads.
fn has_xinput_gamepad() -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};
    // SAFETY: a library of the system and its documented function, given room for its 16 bytes.
    unsafe {
        let xinput = LoadLibraryA(c"xinput1_4.dll".as_ptr().cast());
        GetProcAddress(xinput, c"XInputGetState".as_ptr().cast()).is_some_and(|state| {
            let state: unsafe extern "system" fn(u32, *mut [u32; 4]) -> u32 =
                std::mem::transmute(state);
            (0..4).any(|pad| state(pad, &mut [0; 4]) == 0)
        })
    }
}

fn has_hid_gamepad() -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    if crate::window::wine_of_ours() {
        return has_xinput_gamepad();
    }
    let user32 = unsafe { GetModuleHandleA(c"user32.dll".as_ptr().cast()) };
    if user32.is_null() {
        return true;
    }
    let (Some(list_p), Some(info_p)) = (
        unsafe { GetProcAddress(user32, c"GetRawInputDeviceList".as_ptr().cast()) },
        unsafe { GetProcAddress(user32, c"GetRawInputDeviceInfoW".as_ptr().cast()) },
    ) else {
        return true;
    };
    let list_fn: unsafe extern "system" fn(*mut [usize; 2], *mut u32, u32) -> u32 =
        unsafe { std::mem::transmute(list_p) };
    let info_fn: unsafe extern "system" fn(usize, u32, *mut u32, *mut u32) -> u32 =
        unsafe { std::mem::transmute(info_p) };
    let mut count = 0u32;
    if unsafe { list_fn(std::ptr::null_mut(), &mut count, 16) } == u32::MAX {
        return true;
    }
    let mut devices = vec![[0usize; 2]; count as usize];
    let got = unsafe { list_fn(devices.as_mut_ptr(), &mut count, 16) };
    if got == u32::MAX {
        return true;
    }
    for &[dev, kind] in &devices[..got as usize] {
        if kind as u32 != 2 {
            continue;
        }
        let mut info = [32u32, 0, 0, 0, 0, 0, 0, 0];
        let mut sz = 32u32;
        if unsafe { info_fn(dev, 0x2000_000B, info.as_mut_ptr(), &mut sz) } != u32::MAX
            && is_hid_gamepad_usage(info[5] as u16, (info[5] >> 16) as u16)
        {
            return true;
        }
    }
    false
}

fn unregister_hid_hotplug() {
    let h = SDL_NOTIFY.swap(0, AcqRel);
    let unreg = CM_UNREGISTER.load(Acquire);
    if h != 0 && unreg != 0 {
        let f: unsafe extern "system" fn(usize) -> u32 = unsafe { std::mem::transmute(unreg) };
        unsafe { f(h) };
    }
}

pub(crate) fn exit_sdl() {
    SDL_DEFERRED.store(false, Release);
    unregister_hid_hotplug();
}

unsafe extern "system" fn on_hid_notify(
    _: usize,
    _: *mut core::ffi::c_void,
    action: u32,
    _: *const core::ffi::c_void,
    _: u32,
) -> u32 {
    if action == 0 && SDL_DEFERRED.swap(false, AcqRel) {
        let _ = crate::qt::on_main(|| {
            unregister_hid_hotplug();
            let sub = SDL_INIT_SUB.load(Acquire);
            if sub != 0 {
                let real: unsafe extern "C" fn(u32) -> bool = unsafe { std::mem::transmute(sub) };
                let ok = unsafe { real(0x3000) };
                line(format_args!(
                    "frame: HID arrival initialized SDL(0x3000) ok={ok}"
                ));
                hold(100);
            }
        });
    }
    0
}

fn register_hid_hotplug() -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};
    let cfg = unsafe { LoadLibraryA(c"cfgmgr32.dll".as_ptr().cast()) };
    if cfg.is_null() {
        return false;
    }
    let (Some(reg), Some(unreg)) = (
        unsafe { GetProcAddress(cfg, c"CM_Register_Notification".as_ptr().cast()) },
        unsafe { GetProcAddress(cfg, c"CM_Unregister_Notification".as_ptr().cast()) },
    ) else {
        return false;
    };
    CM_UNREGISTER.store(unreg as usize, Release);
    let reg: unsafe extern "system" fn(
        *const u8,
        *mut core::ffi::c_void,
        unsafe extern "system" fn(
            usize,
            *mut core::ffi::c_void,
            u32,
            *const core::ffi::c_void,
            u32,
        ) -> u32,
        *mut usize,
    ) -> u32 = unsafe { std::mem::transmute(reg) };
    let mut filter = [0u8; 416];
    filter[0..4].copy_from_slice(&416u32.to_le_bytes());
    filter[16..32].copy_from_slice(&[
        0xB2, 0x55, 0x1E, 0x4D, 0x6F, 0xF1, 0xCF, 0x11, 0x88, 0xCB, 0x00, 0x11, 0x11, 0x00, 0x00,
        0x30,
    ]);
    let mut handle = 0usize;
    if unsafe {
        reg(
            filter.as_ptr(),
            std::ptr::null_mut(),
            on_hid_notify,
            &mut handle,
        )
    } != 0
        || handle == 0
    {
        return false;
    }
    SDL_NOTIFY.store(handle, Release);
    true
}

unsafe extern "C" fn sdl_init_hook(flags: u32) -> bool {
    let real: unsafe extern "C" fn(u32) -> bool =
        unsafe { std::mem::transmute(SDL_INIT_SUB.load(Acquire)) };
    if flags == 0x3000 {
        SDL_DEFERRED.store(true, Release);
        if register_hid_hotplug() {
            if !has_hid_gamepad() && unsafe { real(0x4000) } {
                line(format_args!(
                    "frame: deferred SDL_Init(0x3000) until HID arrival"
                ));
                return true;
            }
            SDL_DEFERRED.store(false, Release);
            unregister_hid_hotplug();
        } else {
            SDL_DEFERRED.store(false, Release);
        }
    }
    unsafe { real(flags) }
}

fn install_lazy_sdl_init(base: usize, rules: &Rules) {
    if rules.sdl_init == 0 || rules.sdl_init_sub == 0 || !Speed::LazyGamepad.on() {
        return;
    }
    // SAFETY: a stub of the mapped host image, per the manifest; the engine has not run it yet.
    if unsafe {
        stub(
            base + rules.sdl_init as usize,
            sdl_init_hook as *const () as usize,
            &SDL_INIT_SUB,
        )
    } {
        line(format_args!(
            "frame: lazy SDL_Init armed ({:#x} -> {:#x})",
            rules.sdl_init, rules.sdl_init_sub
        ));
    }
}

static JOIN_ENUM: AtomicUsize = AtomicUsize::new(0);

/// Studio leaves the value unset for a text it does not know, and a player then joins a place whose
/// owner is whatever lay in memory: Roblox's bar and player list stop at it.
unsafe extern "system" fn join_enum(kind: usize, text: *const i8, value: *mut u32) -> bool {
    unsafe {
        let real: unsafe extern "system" fn(usize, *const i8, *mut u32) -> bool =
            std::mem::transmute(JOIN_ENUM.load(Acquire));
        *value = 0;
        real(kind, text, value)
    }
}

/// The registered event type, once the engine has registered it.
fn update_type() -> Option<u16> {
    // SAFETY: an `int` in the host image's data, written once on the main thread.
    let t = unsafe { *(TYPE_ADDRESS.load(Relaxed) as *const i32) };
    u16::try_from(t).ok().filter(|&t| t >= 1000)
}

// ---------------------------------------------------------------------------------------
// Gate.

/// Steps the engine still makes after the last activity, so its replies and follow-up
/// work (change history, selection) settle before it parks.
const GRACE: u32 = 8;

struct Gate {
    /// Receivers whose update event is held. A closed place's views die while held.
    held: Vec<crate::qt::Tracked>,
    grace: u32,
    /// More than a timer kept the engine from resting since it last did (see `asked`).
    asked: bool,
}

static GATE: Mutex<Gate> = Mutex::new(Gate {
    held: Vec::new(),
    grace: 0,
    asked: true,
});
/// Loading needs the engine's own pace until the requested session is ready.
static READY: AtomicBool = AtomicBool::new(false);
/// Bridge work in flight outside the Luau queues: saves, frames, shutdown.
static WORK: AtomicUsize = AtomicUsize::new(0);
/// The gate paused the engine's fast multimedia timers when it parked (see qt.rs).
static PAUSED: AtomicBool = AtomicBool::new(false);
/// The person has plugins. One may wait for the web at any time, as Rojo does for a change.
pub(crate) static PLUGINS: AtomicBool = AtomicBool::new(false);
/// Luau of the open place, of a plugin or a tween ran by itself in the last step, and in the last
/// that draws.
static WORKS: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];
/// When the next sleeping thread of the open place wakes, on the bridge's clock.
static NEXT_WAKE: AtomicU64 = AtomicU64::new(u64::MAX);
/// It was roused for that, and `Heartbeat` has not come since.
static ROUSED: AtomicBool = AtomicBool::new(false);
/// The viewport is hidden by the shell (minimized or covered by a script tab).
static VIEWPORT_HIDDEN: AtomicBool = AtomicBool::new(false);
/// Push every Play viewport frame directly without waiting for per-frame `RequestFrame`s.
static STREAMING: AtomicBool = AtomicBool::new(false);
/// Process is shutting down; stop waiting on consumer mutexes or emitting frames.
static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

pub fn shutdown() {
    SHUTTING_DOWN.store(true, Release);
    STREAMING.store(false, Release);
}

pub(crate) fn shutting_down() -> bool {
    SHUTTING_DOWN.load(Acquire)
}

pub fn set_streaming(on: bool) {
    STREAMING.store(on, Release);
}

fn drawing(table: &[Entry]) -> bool {
    STREAMING.load(Acquire)
        || table.iter().any(|e| e.request.is_some())
        || crate::headless::filming()
}

/// The step's drawing answered a request for the 3D view.
static ANSWERED: AtomicBool = AtomicBool::new(false);

pub fn take_answered() -> bool {
    ANSWERED.swap(false, Relaxed)
}

/// A frame is asked for, or a viewer takes every one.
pub fn wanted() -> bool {
    drawing(&TABLE.lock().unwrap())
}

/// `request` has its answer: the next frame is not one.
pub fn forget(request: u64) {
    let mut table = TABLE.lock().unwrap();
    for e in table.iter_mut().filter(|e| e.request == Some(request)) {
        e.request = None;
    }
}

fn can_stream() -> bool {
    !SHUTTING_DOWN.load(Acquire) && crate::luau::play_active()
}

/// Pending one-shot phase-transition purge+trim on next park (EditOpen / PostPlay).
static PENDING_TRIM: AtomicBool = AtomicBool::new(false);
/// Pending quiet post-Play follow-up purge (runs on trimmer thread after engine stays quiet).
static PURGE_POST_PLAY: AtomicBool = AtomicBool::new(false);
static PLAY_TRIMS: AtomicU8 = AtomicU8::new(0);
static PURGE_PICTURE: AtomicBool = AtomicBool::new(false);
static TRIM_WARP: AtomicBool = AtomicBool::new(false);
static PURGE_WIDGET: AtomicBool = AtomicBool::new(false);

pub(crate) fn picture_cleanup_pending() -> bool {
    PURGE_PICTURE.load(Relaxed)
}

pub fn session_started() -> bool {
    READY.load(Acquire)
}

pub fn session_ready() {
    READY.store(true, Release);
    PENDING_TRIM.store(true, Release);
}

/// Return memory the next time nothing is pending.
pub fn trim_when_quiet() {
    PENDING_TRIM.store(true, Release);
    wake();
}

static D3D_DEVICE: AtomicUsize = AtomicUsize::new(0);

/// The main thread owns the reference while it is in D3D_DEVICE.
unsafe fn remember_device(chain: Raw) {
    let mut device = std::ptr::null_mut();
    let get_device: unsafe extern "system" fn(Raw, *const Guid, *mut Raw) -> HRESULT =
        unsafe { std::mem::transmute(slot(chain, 7)) };
    if unsafe { get_device(chain, &IID_ID3D11_DEVICE, &mut device) } >= 0 && !device.is_null() {
        unsafe { release(D3D_DEVICE.swap(device as usize, AcqRel) as Raw) };
    }
}

/// A renderer is gone with its device. Main thread.
pub(crate) fn forget_device() {
    // SAFETY: the reference of `remember_device`.
    unsafe { release(D3D_DEVICE.swap(0, AcqRel) as Raw) };
}

/// Whether the device of the view is gone. Main thread.
pub(crate) extern "C" fn device_gone() -> bool {
    let device = D3D_DEVICE.load(Acquire) as Raw;
    // SAFETY: the reference of `remember_device`.
    !device.is_null() && unsafe { crate::d3d::lost(device) }
}

/// WARP can shed temporary storage while the caller keeps the renderer for another picture.
pub(crate) fn finish_picture(released: bool) {
    // SAFETY: the reference of `remember_device`, on the main thread.
    let device = D3D_DEVICE.load(Acquire) as Raw;
    let warp = crate::headless::no_shell()
        && !device.is_null()
        && Speed::Trim.on()
        && crate::window::wine().is_none()
        && unsafe { crate::d3d::by_processor(device) };
    let mut retiring = false;
    if released {
        for e in TABLE.lock().unwrap().iter_mut() {
            e.surface = None;
        }
        let device = D3D_DEVICE.swap(0, AcqRel);
        // DXVK can spend hundreds of milliseconds destroying the device. Leave
        // the views on the main thread, but don't stall simulation for this.
        if device != 0 && crate::headless::no_shell() && crate::window::wine().is_some() {
            // SAFETY: ID3D11Device::GetCreationFlags. Transfer the owned
            // reference only without D3D11_CREATE_DEVICE_SINGLETHREADED.
            let flags: unsafe extern "system" fn(Raw) -> u32 =
                unsafe { std::mem::transmute(slot(device as Raw, 38)) };
            if unsafe { flags(device as Raw) } & 1 == 0 {
                retiring = std::thread::Builder::new()
                    .spawn(move || {
                        unsafe { release(device as Raw) };
                        compact_heaps();
                    })
                    .is_ok();
            }
        }
        if !retiring {
            unsafe { release(device as Raw) };
        }
    } else if !warp {
        return;
    }
    purge_commit();
    if !retiring {
        compact_heaps();
    }
    if warp && released {
        TRIM_WARP.store(true, Release);
    }
    // Edit goes back to sleep after the last picture. Return the renderer's
    // free blocks then, even when the next command arrives before the idle trim.
    if crate::headless::no_shell()
        && (released || crate::qt::test_process() || crate::luau::play_active())
    {
        PURGE_PICTURE.store(true, Release);
        trim_when_parked();
    }
}

/// Studio renews its settings about seven minutes after it starts, on a worker, and rests again
/// without another step. Nothing else would return the 20 MiB that reading them took.
pub(crate) fn settings_renewed() {
    if READY.load(Acquire) && crate::headless::no_shell() {
        PURGE_PICTURE.store(true, Release);
        trim_when_parked();
    }
}

/// Only the heap that all share. Drivers have some of their own that they use without a lock or
/// give up at any time, and compacting one of those meanwhile damages it.
fn compact_heaps() {
    if !Speed::Trim.on() {
        return;
    }
    use windows_sys::Win32::System::{Memory::*, SystemServices::*};
    // SAFETY: this heap locks itself and lives as long as the process.
    unsafe {
        let heap = GetProcessHeap();
        // Release the low-fragmentation heap's cached blocks first so HeapCompact
        // can return the pages they filled. Page heap crashes in HeapSetInformation.
        if crate::headless::no_shell()
            && crate::window::wine().is_none()
            && !cfg!(feature = "wreck")
        {
            let info = HEAP_OPTIMIZE_RESOURCES_INFORMATION {
                Version: HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION,
                Flags: 0,
            };
            HeapSetInformation(
                heap,
                HeapOptimizeResources,
                (&raw const info).cast(),
                size_of_val(&info),
            );
        }
        HeapCompact(heap, 0);
    }
}

pub(crate) fn purge_commit_now() {
    purge_commit();
    compact_heaps();
}

/// Flush deferred destruction while the main thread still owns the device.
pub(crate) fn flush_device() -> Raw {
    let dev = D3D_DEVICE.load(Acquire) as Raw;
    if !dev.is_null() {
        let get_ctx: unsafe extern "system" fn(Raw, *mut Raw) =
            unsafe { std::mem::transmute(slot(dev, 40)) };
        let mut ctx = std::ptr::null_mut();
        unsafe { get_ctx(dev, &mut ctx) };
        if !ctx.is_null() {
            let flush: unsafe extern "system" fn(Raw) =
                unsafe { std::mem::transmute(slot(ctx, 111)) };
            unsafe {
                flush(ctx);
                release(ctx);
            }
        }
    }
    dev
}

fn purge_commit() {
    if !Speed::Trim.on() {
        return;
    }
    let dev = flush_device();
    if !dev.is_null() {
        unsafe { crate::d3d::trim(dev) };
    }
    // Each test with plugin panels adds icons to Qt's shared cache. Clearing
    // drops the pixmaps, but their string keys stay until Qt flushes them.
    if crate::headless::no_shell() {
        for name in [
            "?clear@QPixmapCache@@SAXXZ",
            "?flushDetachedPixmaps@QPixmapCache@@SAXXZ",
        ] {
            if let Ok(release) = crate::qt::bind_dyn::<unsafe extern "C" fn()>("Qt5Gui.dll", name) {
                // SAFETY: static QPixmapCache functions, on the GUI thread.
                unsafe { release() };
            }
        }
    }
    crate::holes::collect();
}

fn trimmer_thread() -> &'static std::thread::Thread {
    static TRIMMER: std::sync::OnceLock<std::thread::Thread> = std::sync::OnceLock::new();
    TRIMMER.get_or_init(|| std::thread::spawn(trimmer).thread().clone())
}

fn schedule_post_play_purge() {
    PURGE_POST_PLAY.store(true, Release);
    // Start the delay over even if a Play pass was already waiting.
    trim_when_parked();
}

/// Keep the engine stepping until the matching `end`.
pub fn begin() {
    WORK.fetch_add(1, AcqRel);
    crate::plugins::unpark_now();
    wake();
}

pub fn end() {
    WORK.fetch_sub(1, AcqRel);
}

static PLAY_CLOSING: AtomicBool = AtomicBool::new(false);
static PLAY_STOPPED: AtomicBool = AtomicBool::new(false);
static PLAY_CLOSE_UNTIL: AtomicU64 = AtomicU64::new(0);
/// The engine gives a game 30 s for its last moment, and then ends it.
const CLOSE_MS: u64 = 40_000;

#[derive(Debug, PartialEq, Eq)]
enum StopPresent {
    NotClosing,
    DropFrame,
    ResumeEdit,
}

fn stop_present_action(closing: bool, stopped: bool, skip_presents: &mut u8) -> StopPresent {
    if !closing {
        return StopPresent::NotClosing;
    }
    if !stopped {
        return StopPresent::DropFrame;
    }
    if *skip_presents > 0 {
        *skip_presents -= 1;
        return StopPresent::DropFrame;
    }
    StopPresent::ResumeEdit
}

/// The test that starts right behind a Stop still has to make its room.
static ROOM: AtomicBool = AtomicBool::new(false);

/// The last test's client is gone, and the scripts of the one that waits are read next.
pub(crate) fn make_room() {
    if ROOM.swap(false, AcqRel) {
        crate::holes::make_way();
    }
}

fn separate_server() -> bool {
    matches!(
        crate::luau::play_mode(),
        renium_ipc::PlayMode::Server { .. }
    )
}

pub(crate) fn on_play_starting() {
    PURGE_POST_PLAY.store(false, Release);
    // The next test may follow before the engine has rested since the last one.
    if crate::headless::on() && PENDING_TRIM.load(Acquire) {
        crate::plugins::bump_collect();
        compact_heaps();
    }
    // A separate server and its players need no space for their copies in the headless editor.
    let separate = separate_server();
    if !crate::headless::no_shell() || !separate {
        // Until the last test is gone, its memory and the room for this one would add up.
        let waits = play_closing() && !separate;
        ROOM.store(waits, Release);
        if !waits {
            crate::holes::make_way();
        }
    }
}

#[cfg(feature = "ordinary")]
mod ordinary;

/// Request the same cleanup as a disconnect. The profiler waits for writers
/// and frees the buffers at a frame boundary. In addition to automatic buffers
/// after a capture (1), the ordinary editor has idle waypoint labels (0).
fn idle_profiler(include_labels: bool) {
    let Some(&[mutex, lock, unlock, buffers, recording, idle, client]) = PROFILER_IDLE.get() else {
        return;
    };
    // SAFETY: the matched profiler's recursive lock, functions and layout. Its
    // disconnect handler likewise calls idle while holding this lock.
    unsafe {
        let mutex = std::mem::transmute::<usize, extern "C" fn() -> usize>(mutex)();
        std::mem::transmute::<usize, extern "C" fn(usize)>(lock)(mutex);
        let state = *(PROFILER_STATE.load(Relaxed) as *const usize);
        let buffers = std::mem::transmute::<usize, extern "C" fn() -> usize>(buffers)();
        let mode = *((buffers + 0x41c) as *const u8);
        // Leave manual sizes, pending resizes, the UI and active sessions alone.
        if state != 0
            && (mode == 1 || (include_labels && mode == 0))
            && *((buffers + 0x41d) as *const u8) == 0
            && *((buffers + 0x408) as *const u64) == *((buffers + 0x410) as *const u64)
            && *((state + 0x30) as *const u32) == 0
            && *((state + 0x38) as *const u64) == 0
            && *((state + 0x44) as *const u32) == 0
            && *((state + 0xc4) as *const u32) == 0
            && *(client as *const usize) == 0
            && !std::mem::transmute::<usize, extern "C" fn() -> bool>(recording)()
        {
            std::mem::transmute::<usize, extern "C" fn()>(idle)();
        }
        std::mem::transmute::<usize, extern "C" fn(usize)>(unlock)(mutex);
    }
}

fn finish_play_close(closed: bool) {
    if closed && COPIES.load(Acquire) == 0 {
        crate::plugins::unpark_for(1500);
        HOLD.fetch_max(clock() + 1500, Relaxed);
        if crate::luau::play_state() == renium_ipc::PlayState::Stopped {
            idle_profiler(false);
            PENDING_TRIM.store(true, Release);
            schedule_post_play_purge();
        }
        crate::worker::on_play_closed();
    }
}

pub(crate) fn mark_play_closing() {
    PLAY_STOPPED.store(false, Release);
    PLAY_CLOSE_UNTIL.store(clock() + CLOSE_MS, Relaxed);
    PLAY_CLOSING.store(true, Release);
    crate::plugins::unpark_for(30_000);
}

pub(crate) fn clear_play_closing() {
    PLAY_CLOSING.store(false, Release);
    PLAY_STOPPED.store(false, Release);
}

pub(crate) fn on_play_stopped() {
    PLAY_CLOSE_UNTIL.store(clock() + CLOSE_MS, Relaxed);
    // Headless shows no picture of Edit that the next test could wait for.
    if crate::headless::on() {
        // The server's view is gone. A capture of it ends with the next frame of Edit.
        focus_viewport(&mut TABLE.lock().unwrap(), &Target::Viewport);
        crate::forget::empty_signals();
        crate::forget::end_products();
        crate::forget::end_packs();
        finish_play_close(PLAY_CLOSING.swap(false, AcqRel));
        return wake();
    }
    let mut table = TABLE.lock().unwrap();
    PLAY_STOPPED.store(true, Release);
    if let Some(e) = focus_viewport(&mut table, &Target::Viewport)
        && view_closing()
    {
        e.skip_presents = e.skip_presents.max(1);
    }
    drop(table);
    wake();
}

pub(crate) fn on_focus_changed() {
    let mut table = TABLE.lock().unwrap();
    let target = active_viewport_target(&table);
    let (w, h) = table
        .iter()
        .find(|e| e.target == Target::Viewport)
        .map(|e| (e.width, e.height))
        .unwrap_or((0, 0));
    let resize = focus_viewport(&mut table, &target).and_then(|e| {
        if e.target == Target::ServerViewport && w != 0 && h != 0 && (e.width, e.height) != (w, h) {
            (e.width, e.height, e.misses) = (w, h, 0);
            (e.hwnd != 0).then_some((e.hwnd, w, h))
        } else {
            None
        }
    });
    drop(table);
    if let Some((hwnd, w, h)) = resize {
        let _ = crate::qt::on_main(move || {
            let _ = crate::qt::set_fixed_size(hwnd, w, h);
        });
    }
    wake();
}

/// The place's own picture is not back yet.
pub(crate) fn view_closing() -> bool {
    PLAY_CLOSING.load(Acquire) && clock() < PLAY_CLOSE_UNTIL.load(Relaxed)
}

/// The engine is not done with the last test, and drops a new one.
pub(crate) fn play_closing() -> bool {
    use renium_ipc::PlayState::Running;
    view_closing()
        || (matches!(COPIES.load(Acquire), 1 | 2) || crate::closing::hears())
            && !matches!(crate::luau::play_state(), Running(_))
            && clock() < PLAY_CLOSE_UNTIL.load(Relaxed)
}

/// What that is, for the trace.
pub(crate) fn what_closes() -> String {
    let (copies, state) = (COPIES.load(Acquire), crate::luau::play_state());
    let (view, hears) = (view_closing(), crate::closing::hears());
    format!("view {view}, copies {copies}, debugger {hears}, {state:?}")
}

/// Deliver the held update events: the engine steps again from its next event loop pass.
/// Callers record their pending work before waking, so the gate cannot park past it.
pub fn wake() {
    live();
    wake_with(GRACE, true);
}

fn wake_with(grace: u32, asked: bool) {
    static WAS_PLAYING: AtomicBool = AtomicBool::new(false);
    let playing = crate::luau::play_state() != renium_ipc::PlayState::Stopped;
    if WAS_PLAYING.swap(playing, Relaxed) && !playing {
        PENDING_TRIM.store(true, Release);
        schedule_post_play_purge();
    }
    let held = {
        let mut gate = GATE.lock().unwrap();
        gate.grace = gate.grace.max(grace);
        gate.asked |= asked;
        let held = std::mem::take(&mut gate.held);
        if held.is_empty() {
            return;
        }
        STEPS.store(true, Release);
        if asked {
            LISTENS.store(false, Relaxed);
        }
        held
    };
    let Some(kind) = update_type() else { return };
    // Objects die on the main thread, so only there is a live one still live when posted to.
    let posted = crate::qt::on_main(move || {
        let mut lives = false;
        for receiver in held {
            match receiver.post(kind) {
                Ok(posted) => lives |= posted,
                Err(e) => trace::fault(code::QT, &format!("frame: wake: {e}")),
            }
        }
        if !lives {
            STEPS.store(false, Release);
        }
    });
    if let Err(e) = posted {
        trace::fault(code::QT, &format!("frame: wake: {e}"));
    }
}

fn input_pending(e: &Entry) -> bool {
    e.applied_seq < e.input_seq
        || e.steps > 0
        || (e.chain != 0 && (e.skip_presents > 0 || !e.after_step.is_empty()))
}

pub(crate) fn set_plugins(enabled: bool) {
    if PLUGINS.swap(enabled, AcqRel) != enabled {
        crate::plugins::unpark_now();
        wake();
    }
}

/// Whether the open place needs the next step too, from its own step.
pub(crate) fn works(draws: bool, works: bool) {
    WORKS[usize::from(draws)].store(works, Release);
    if !draws && !crate::beat::inside() {
        ROUSED.store(false, Release);
    }
}

/// Code of the open place or of a plugin ran that is no listener of every step.
pub(crate) fn ran() {
    GATE.lock().unwrap().asked = true;
    ANSWERS.store(clock() + 60_000, Relaxed);
    look_for(30_000, &RAN);
}

/// Whether such code, a request or an answer from the web to such code kept the engine from resting
/// since it last did. If not, it only woke by itself, and what it adds now is its own.
pub(crate) fn asked() -> bool {
    GATE.lock().unwrap().asked
}

/// When somebody last asked for something, or something last changed.
static LIVE: AtomicU64 = AtomicU64::new(0);

pub(crate) fn live() {
    LIVE.store(clock(), Relaxed);
}

/// Seconds between the steps for listeners that run in each of them and do nothing: once that has
/// gone on for five seconds, a twentieth of its time, up to half a second. Without a window nobody
/// looks, so there it goes on, but for a wait that other code made itself out of steps. Where they
/// get steps of their own (see `beat`), it begins after one second.
pub(crate) fn pace() -> Option<f64> {
    let [quiet, ran] = [&LIVE, &RAN].map(since);
    let most = if crate::headless::on() {
        (ran / 20.).max(0.5)
    } else {
        0.5
    };
    (quiet > if crate::beat::on() { 1. } else { 5. }).then_some((quiet / 20.).min(most))
}

/// When such code last ran, when something last came from the web for it, and until when it may
/// still wait for something to load, which reports nothing.
static RAN: AtomicU64 = AtomicU64::new(0);
static CAME: AtomicU64 = AtomicU64::new(0);
static LOOKS: AtomicU64 = AtomicU64::new(0);

/// Seconds since then.
fn since(at: &AtomicU64) -> f64 {
    clock().saturating_sub(at.load(Relaxed)) as f64 / 1000.
}

fn look_for(ms: u64, from: &AtomicU64) {
    from.store(clock(), Relaxed);
    LOOKS.fetch_max(clock() + ms, Relaxed);
}

/// Seconds until the next look for that. Where listeners get steps anyway, it is one look behind the
/// last that came: that may still have been on its way through the engine.
pub(crate) fn awaits(listens: bool) -> Option<f64> {
    let [ran, came] = [&RAN, &CAME].map(since);
    if listens {
        return (came < LATER).then_some(LATER - came);
    }
    (clock() < LOOKS.load(Relaxed)).then_some((ran.min(came) / 2.).max(0.1))
}

const LATER: f64 = 0.5;

/// Until when code of the open place may wait for an answer from the web.
static ANSWERS: AtomicU64 = AtomicU64::new(0);

/// Something came from the web, `here` from a program on this PC, which may be for a plugin or for
/// code of the open place. The engine talks to Roblox by itself, so where nobody looks at the stand-in
/// view, or no such code waits, what comes from elsewhere waits for a twentieth of the time since it
/// ran, up to `LATER`. Without the window nothing waits: a request may be older than that is known.
pub(crate) fn web_answer(here: bool) {
    if here {
        crate::plugins::worked();
    }
    let waited_for = clock() < ANSWERS.load(Relaxed);
    if !waited_for && !PLUGINS.load(Acquire) {
        return;
    }
    look_for(if waited_for { 30_000 } else { 2_000 }, &CAME);
    let at_once = here || crate::headless::no_shell() || waited_for && !crate::headless::on();
    let late = (since(&RAN) / 20.).min(LATER);
    if at_once || late < 0.05 {
        // One step, however long it takes to come, and those in which it may still be on its way.
        ROUSED.store(true, Release);
        step(if waited_for { 50 } else { 20 }, waited_for);
    } else {
        let at = clock() + (late * 1000.) as u64;
        if NEXT_WAKE.fetch_min(at, SeqCst) > at && PAUSED.load(SeqCst) {
            alarm().unpark();
        }
    }
}

/// `listens`: the step then is one for listeners.
pub(crate) fn wake_in(ms: f64, listens: bool) {
    LISTENS.store(listens, Relaxed);
    let at = clock().saturating_add(ms.ceil() as u64);
    // A step for listeners alone puts nothing off.
    if crate::beat::inside() {
        if NEXT_WAKE.fetch_min(at, SeqCst) <= at {
            return;
        }
    } else {
        NEXT_WAKE.store(at, SeqCst);
    }
    if PAUSED.load(SeqCst) {
        alarm().unpark();
    }
}

// A closed place can lose its last upload after the final heap pass.
// Use the alarm's clock without requesting a step from the engine.
static NEXT_PACK_CHECK: AtomicU64 = AtomicU64::new(u64::MAX);

pub(crate) fn check_packs_later() {
    if NEXT_PACK_CHECK.fetch_min(clock() + 250, AcqRel) == u64::MAX {
        alarm().unpark();
    }
}

/// Wakes the parked engine for the next sleeping thread.
fn alarm() -> &'static std::thread::Thread {
    static ALARM: std::sync::OnceLock<std::thread::Thread> = std::sync::OnceLock::new();
    ALARM.get_or_init(|| {
        let ring = || {
            loop {
                let at = NEXT_WAKE.load(Acquire);
                let packs = NEXT_PACK_CHECK.load(Acquire);
                let now = clock();
                if at <= now {
                    let _ = NEXT_WAKE.compare_exchange(at, u64::MAX, AcqRel, Relaxed);
                    // One step, however long it takes to come.
                    ROUSED.store(true, Release);
                    crate::plugins::unpark_now();
                    wake_with(0, false);
                } else if packs <= now {
                    NEXT_PACK_CHECK.store(u64::MAX, Release);
                    crate::forget::retry_packs();
                } else {
                    std::thread::park_timeout(Duration::from_millis(at.min(packs) - now));
                }
            }
        };
        std::thread::spawn(ring).thread().clone()
    })
}

/// Luau of the open place, of a plugin or a tween needs every step.
pub(crate) fn working() -> bool {
    ROUSED.load(Acquire) || clock() < STEP.load(Relaxed) || WORKS.iter().any(|w| w.load(Acquire))
}

/// The engine is held although listeners wait for steps.
pub(crate) fn rests_between_listeners() -> bool {
    LISTENS.load(Relaxed)
        && PAUSED.load(SeqCst)
        && !STEPS.load(Acquire)
        && crate::luau::play_state() == renium_ipc::PlayState::Stopped
}

/// After a step for listeners alone: whole ones, if that needs them.
pub(crate) fn go_on() {
    if working() {
        crate::plugins::unpark_now();
        wake_with(0, false);
    }
}

fn idle(gate: &Gate, table: &[Entry]) -> bool {
    Speed::IdleGate.on()
        && READY.load(Acquire)
        && gate.grace == 0
        && WORK.load(Acquire) == 0
        && !crate::luau::busy()
        && !play_closing()
        && !crate::headless::resized()
        && table
            .iter()
            .all(|e| e.request.is_none() && !input_pending(e))
        && clock() >= HOLD.load(Relaxed)
}

pub fn has_pending() -> bool {
    !Speed::IdleGate.on()
        || STEPS.load(Acquire)
        || working()
        || !READY.load(Acquire)
        || WORK.load(Acquire) != 0
        || clock() < HOLD.load(Relaxed)
        || crate::headless::resized()
        || TABLE
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.request.is_some() || input_pending(e))
}

/// From waking the engine or a step of it until its next step is held. The main thread must not
/// park meanwhile: Qt may deliver what was posted with a timer, which a parked thread has not.
static STEPS: AtomicBool = AtomicBool::new(false);

/// Milliseconds on the bridge's clock until which the engine keeps stepping.
static HOLD: AtomicU64 = AtomicU64::new(0);

pub(crate) fn clock() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
}

/// Keep the engine stepping for `ms` from now, so plugin input and commands settle and draw.
pub fn hold(ms: u64) {
    HOLD.fetch_max(clock() + ms, Relaxed);
    crate::plugins::unpark_now();
    wake();
}

/// Until when the engine keeps stepping without a picture, on the same clock.
static STEP: AtomicU64 = AtomicU64::new(0);

/// Like `hold`, but nothing is drawn that nobody asks for. `asked`: not only the engine may
/// want these steps.
pub(crate) fn step(ms: u64, asked: bool) {
    STEP.fetch_max(clock() + ms, Relaxed);
    crate::plugins::unpark_now();
    wake_with(0, asked);
}

/// Parks so far; a trim only applies to a park that lasted the whole delay. Steps that only a plugin's
/// timer or listener wants do not end one: a single listener to every step brings two a second.
static PARKS: AtomicU64 = AtomicU64::new(0);

/// There was another step since the last park, or a trim came to nothing.
static STIRRED: AtomicBool = AtomicBool::new(true);

/// Parked this long, collect idle allocator caches and compact the process heap.
const TRIM_AFTER: std::time::Duration = std::time::Duration::from_secs(30);

pub(crate) fn trim_when_parked() {
    PARKS.fetch_add(1, Relaxed);
    trimmer_thread().unpark();
}

const SETTLE_AFTER: std::time::Duration = std::time::Duration::from_millis(1500);
const WIDGET_PURGE_AFTER: std::time::Duration = std::time::Duration::from_millis(600);

/// Multiplayer can start and trim Edit while Solo is still in BindToClose.
/// If that pass has already started, trim again with the old server gone.
pub(crate) fn local_server_destroyed() {
    if crate::headless::no_shell()
        && crate::luau::play_active()
        && separate_server()
        && PLAY_TRIMS.fetch_max(1, Release) == 0
    {
        trim_when_parked();
    }
}

pub(crate) fn test_settling() -> bool {
    PLAY_TRIMS.load(Relaxed) != 0
}

/// The client's scripts start in its first step, which takes a second or more. A pass over the heap
/// would hold them up and find little: they still take most of what it gives back.
static CLIENT_STARTS: AtomicBool = AtomicBool::new(false);

pub(crate) fn client_starting() -> bool {
    CLIENT_STARTS.load(Relaxed)
}

/// The scripts for both copies have been read when the server is up, and that leaves some 50 MB
/// free among what stays. The client takes as much again half a second later.
static BEFORE_CLIENT: AtomicBool = AtomicBool::new(false);

pub(crate) fn client_steps() {
    if client_starting() && CLIENT_STARTS.swap(false, AcqRel) {
        trimmer_thread().unpark();
    }
}

/// A test server or player never parks, so its startup heaps would stay with it until exit.
pub(crate) fn test_loaded(client: bool) {
    if crate::headless::no_shell() {
        CLIENT_STARTS.store(client, Release);
        BEFORE_CLIENT.store(
            !client
                && !crate::qt::test_process()
                && matches!(
                    crate::luau::play_mode(),
                    renium_ipc::PlayMode::Solo | renium_ipc::PlayMode::Here
                ),
            Release,
        );
        // The client frees more after its first steps and again when Luau collects.
        // A separate server has more to return once the players have connected.
        let passes = if client {
            3
        } else if crate::qt::test_process() {
            2
        } else {
            1
        };
        PLAY_TRIMS.store(passes, Release);
        trim_when_parked();
    }
}

pub(crate) fn private_bytes() -> usize {
    use windows_sys::Win32::System::{ProcessStatus::*, Threading::GetCurrentProcess};
    // SAFETY: plain numbers, filled in by Windows.
    unsafe {
        let mut memory: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        let size = size_of_val(&memory) as u32;
        GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut memory).cast(), size);
        memory.PrivateUsage
    }
}

fn trimmer() {
    let mut trimmed_awake = false;
    let mut idle_followup = false;
    // On Windows, renderer workers can still be releasing memory a minute after Stop.
    let after_stop_delays: &[u64] = if crate::window::wine().is_none() {
        &[2, 30, 38]
    } else {
        &[2, 30]
    };
    // What the engine had after the last pass of a test.
    let mut settled = None;
    loop {
        if crate::qt::test_process() || crate::luau::play_active() {
            let parked = Instant::now();
            std::thread::park_timeout(TRIM_AFTER);
            if parked.elapsed() >= TRIM_AFTER {
                // When a large allocation goes away, smaller objects can still pin whole pages.
                if settled.is_none_or(|bytes| private_bytes().abs_diff(bytes) < 8 << 20) {
                    // The last picture can leave retired stacks even when the heap stays quiet.
                    release_retired_stacks(&mut LEFT.lock().unwrap());
                    continue;
                }
                PLAY_TRIMS.fetch_max(1, Release);
            }
        } else if LEFT.lock().unwrap().is_empty() {
            std::thread::park();
        } else {
            // Nothing else may wake this for hours, and the last pass left some hundred stacks.
            let parked = Instant::now();
            std::thread::park_timeout(LINK_READ);
            if parked.elapsed() >= LINK_READ {
                release_retired_stacks(&mut LEFT.lock().unwrap());
                continue;
            }
        }
        let mut park = PARKS.load(Relaxed);
        let mut followups: &[u64] = &[];
        loop {
            crate::holes::give_way();
            if TRIM_WARP.swap(false, AcqRel) {
                crate::d3d::trim_warp();
            }
            let followup = !followups.is_empty();
            let post_play = PURGE_POST_PLAY.load(Acquire);
            let after_stop = post_play
                && PENDING_TRIM.load(Acquire)
                && crate::headless::no_shell()
                && !crate::qt::test_process();
            let wait = if let Some((&seconds, rest)) = followups.split_first() {
                followups = rest;
                std::time::Duration::from_secs(seconds)
            } else if after_stop {
                // Give Edit a chance to park after the 1.5 s hold at the end of Play.
                std::time::Duration::from_secs(2)
            } else if BEFORE_CLIENT.swap(false, AcqRel) {
                std::time::Duration::ZERO
            } else if post_play || PURGE_PICTURE.load(Acquire) || PLAY_TRIMS.load(Acquire) != 0 {
                SETTLE_AFTER
            } else if PURGE_WIDGET.load(Acquire) {
                WIDGET_PURGE_AFTER
            } else if crate::headless::no_shell() {
                // A short Edit command can park early. Still give a batch three seconds from
                // its last request, or each command has to fault the same pages back in.
                let quiet = Duration::from_secs_f64(since(&LIVE));
                SETTLE_AFTER.max(Duration::from_secs(3).saturating_sub(quiet))
            } else {
                TRIM_AFTER
            };
            // A wake without another park can spend all the Play passes before the client
            // frees anything. Wait out the remaining time unless the test or park changed.
            let until = Instant::now() + wait;
            if followup && wait > LINK_READ {
                // Most stacks retired during Play have already waited part of the reader delay.
                // Return them first, then the smaller batch left by the last pass.
                for _ in 0..2 {
                    if LEFT.lock().unwrap().is_empty() {
                        break;
                    }
                    std::thread::park_timeout(LINK_READ / 2);
                    release_retired_stacks(&mut LEFT.lock().unwrap());
                    if PARKS.load(Relaxed) != park {
                        break;
                    }
                }
            } else {
                std::thread::park_timeout(wait);
            }
            while (after_stop || followup || test_settling() || PURGE_PICTURE.load(Acquire))
                && PARKS.load(Relaxed) == park
                && let Some(left) = until.checked_duration_since(Instant::now())
            {
                std::thread::park_timeout(left);
            }
            while CLIENT_STARTS.load(Acquire)
                && crate::luau::play_active()
                && PARKS.load(Relaxed) == park
            {
                std::thread::park_timeout(SETTLE_AFTER);
            }
            let now = PARKS.load(Relaxed);
            if now != park {
                park = now;
                followups = &[];
                continue;
            }
            let trims = PLAY_TRIMS.swap(0, AcqRel);
            let picture = PURGE_PICTURE.swap(false, AcqRel);
            crate::pools::read_settings();
            // Edit can already be parked when the server's first pass comes due.
            if !PAUSED.load(Relaxed) || trims != 0 && crate::luau::play_active() {
                STIRRED.store(true, Release);
                if after_stop
                    && !test_there()
                    && crate::luau::play_state() == renium_ipc::PlayState::Stopped
                {
                    // Continuous commands can keep Edit awake indefinitely. Leave the full
                    // idle pass pending and return these blocks to it when the editor parks.
                    crate::plugins::bump_collect();
                    crate::holes::give_back(true, trimmed_awake && !followup);
                    trim_stacks();
                    trimmed_awake = true;
                    if !followup {
                        // Workers free more after this, as they do at rest.
                        followups = &[2, 30];
                    }
                    if !followups.is_empty() {
                        continue;
                    }
                } else if (trims != 0 || followup || picture)
                    && (crate::qt::test_process() || crate::luau::play_active())
                {
                    if followup {
                        crate::patch::source::settled();
                    }
                    crate::window::enable_idle_mimalloc();
                    crate::plugins::bump_collect();
                    compact_heaps();
                    if Speed::PlayHoles.on() {
                        if trimmed_awake
                            && trims != 0
                            && !crate::qt::test_process()
                            && separate_server()
                        {
                            // The old Solo's small blocks can now free whole pages, as at Stop.
                            crate::holes::give_back(true, true);
                        } else {
                            crate::holes::in_play(followup || trims == 1, picture && trims == 0);
                        }
                        trim_stacks();
                        settled = Some(private_bytes());
                        trimmed_awake = true;
                        if trims > 2 {
                            PLAY_TRIMS.fetch_max(trims - 1, Release);
                            continue;
                        }
                        if trims == 2 {
                            // There is more to return 20 and 40 seconds after the first
                            // collection. Stop there.
                            followups = &[5, 20, 20];
                        }
                        if !followups.is_empty() {
                            continue;
                        }
                    }
                }
            } else {
                let post_play = PURGE_POST_PLAY.swap(false, AcqRel);
                let purge = post_play | PURGE_WIDGET.swap(false, AcqRel);
                let stopped = crate::luau::play_state() == renium_ipc::PlayState::Stopped;
                crate::plugins::bump_collect();
                if stopped {
                    let _ = crate::qt::on_main(|| {
                        if PAUSED.load(Relaxed) {
                            if !test_there() {
                                crate::luau::undisturbed(crate::forget::let_go);
                            }
                            // A request outliving Stop can lose its producer later.
                            crate::forget::end_products();
                            crate::forget::end_packs();
                            crate::forget::shrink_interned();
                            crate::d3d_tile::compact_idle();
                            purge_commit();
                        } else {
                            STIRRED.store(true, Release);
                        }
                    });
                }
                if stopped {
                    // A page can lose its last object even after Edit parks. Revisit
                    // the earlier gaps once the workers have finished freeing theirs.
                    let again = std::mem::take(&mut trimmed_awake)
                        || idle_followup && followup && wait >= TRIM_AFTER;
                    crate::holes::give_back(crate::headless::no_shell(), again);
                    trim_stacks();
                }
                // The gap search and stack walk have dropped their scratch buffers.
                compact_heaps();
                if (post_play || picture) && stopped && crate::headless::no_shell() {
                    // Releasing the renderer can cancel the passes scheduled at Stop.
                    // Workers free several MiB more about 20–30 seconds later.
                    followups = after_stop_delays;
                } else if idle_followup && stopped && !followup {
                    // Another request interrupted the wait after Stop.
                    followups = &after_stop_delays[1..];
                }
                idle_followup = stopped && !followups.is_empty();
                if stopped && (purge || !followups.is_empty()) {
                    continue;
                }
            }
            break;
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Update {
    Normal,
    Viewport,
    Hold,
}

fn update(quiet: bool, plugins: bool) -> Update {
    match (quiet, plugins) {
        (false, _) => Update::Normal,
        (true, true) => Update::Viewport,
        (true, false) => Update::Hold,
    }
}

/// The application event filter: hold or pass the engine's update events. Main thread.
fn filter(receiver: usize, kind: u16) -> bool {
    // QEvent::Show and QEvent::Hide
    if kind == 17
        && crate::headless::no_shell()
        && let Ok(id) = crate::qt::object_name(receiver)
        && !id.is_empty()
        && let Ok(class) = crate::qt::class_name(receiver)
        && plugin_widget(&class, &id)
    {
        // The relay registers the panel's native window as it handles Show.
        let _ = crate::qt::on_main(move || {
            if let Some(hwnd) = window(&Target::Widget(id))
                && crate::qt::find(hwnd) == receiver
            {
                crate::plugins::focus_window(hwnd);
            }
        });
    } else if kind == 18 {
        crate::plugins::hidden_panel(receiver);
    }
    if Some(kind) != update_type() {
        return false;
    }
    let mode = {
        let mut gate = GATE.lock().unwrap();
        let mut table = TABLE.lock().unwrap();
        let mode = update(idle(&gate, &table), working());
        STEPS.store(mode != Update::Hold, Release);
        if mode == Update::Hold {
            gate.asked = false;
            if !gate.held.iter().any(|r| r.is(receiver)) {
                match crate::qt::track(receiver) {
                    Ok(r) => gate.held.push(r),
                    Err(e) => trace::fault(code::QT, &format!("frame: hold: {e}")),
                }
            }
        }
        gate.grace = gate.grace.saturating_sub(1);
        for e in table.iter_mut() {
            if e.request.is_none() && e.applied_seq >= e.input_seq {
                e.steps = e.steps.saturating_sub(1);
            }
        }
        if mode != Update::Hold {
            let window = viewed(&table).map_or(0, |(_, window)| window);
            crate::headless::before_frame(drawing(&table), mode == Update::Viewport, window);
        }
        mode
    };
    // Finish startup even with plugins, but never compact live render targets between frames.
    if mode != Update::Normal && PENDING_TRIM.swap(false, AcqRel) {
        crate::window::enable_idle_mimalloc();
        crate::plugins::bump_collect();
        crate::play_place::settle();
        purge_commit_now();
        PURGE_POST_PLAY.store(true, Release);
    }
    if mode == Update::Normal {
        STIRRED.store(true, Release);
    }
    if mode == Update::Hold {
        if !PAUSED.swap(true, SeqCst) {
            crate::qt::pause_fast_timers(true);
            if STIRRED.swap(false, AcqRel) {
                trim_when_parked();
            }
            alarm().unpark();
        }
        return true;
    }
    if PAUSED.swap(false, Relaxed) {
        WOKE.store(clock(), Relaxed);
        crate::qt::pause_fast_timers(false);
    }
    sync_visibility(mode == Update::Viewport);
    // The engine is about to draw: it must own the surface.
    acquire();
    title_widgets();
    false
}

fn sync_visibility(viewport_only: bool) {
    // A script can cover the viewport even in the middle of input. With no visible view, PreRender
    // never takes the next event, and a player has no RenderStepped. Nobody can click it back here.
    if crate::headless::no_shell()
        && match crate::luau::play_state() {
            renium_ipc::PlayState::Stopped => {
                crate::headless::tested() || crate::luau::serving_edit()
            }
            state => matches!(state, renium_ipc::PlayState::Running(_)),
        }
    {
        ensure_visible(&Target::Viewport);
    }
    // A hidden view's side runs no RenderStepped, and without a renderer nothing shows it again.
    if !READY.load(Acquire) || !Speed::HideViews.on() || crate::headless::on() {
        return;
    }
    let playing = crate::luau::play_state() != renium_ipc::PlayState::Stopped || view_closing();
    let toggles: Vec<(usize, bool)> = {
        let mut table = TABLE.lock().unwrap();
        let active_vp = active_viewport_target(&table);
        let any_req = table.iter().any(|e| e.request.is_some());
        let any_input = table.iter().any(input_pending);
        let filming = crate::headless::filming();
        table
            .iter_mut()
            .filter(|e| e.hwnd != 0 && e.chain != 0)
            .filter_map(|e| {
                // Hiding every view keeps Heartbeat alive but stops RenderStepped.
                let want = if viewport_only || filming && e.target == active_vp {
                    e.target == active_vp
                } else if filming && crate::headless::films(panel_of(&e.target)) {
                    true
                } else if playing {
                    if is_viewport(&e.target) {
                        (e.target == active_vp || (e.target == Target::Viewport && view_closing()))
                            && (!VIEWPORT_HIDDEN.load(Acquire)
                                || e.request.is_some()
                                || view_closing())
                    } else {
                        true
                    }
                } else if any_req {
                    e.request.is_some() || input_pending(e)
                } else if any_input {
                    input_pending(e)
                } else {
                    e.visible
                };
                (want != e.visible).then(|| {
                    e.visible = want;
                    (e.hwnd, want)
                })
            })
            .collect()
    };
    for (hwnd, want) in toggles {
        line(format_args!("frame: visibility {hwnd:#x} {want}"));
        let _ = crate::qt::set_visible(hwnd, want);
    }
}

pub fn ensure_visible(target: &Target) {
    let hwnd = TABLE
        .lock()
        .unwrap()
        .iter_mut()
        .find(|e| &e.target == target && e.hwnd != 0)
        .map(|e| {
            e.visible = true;
            e.hwnd
        });
    if let Some(hwnd) = hwnd {
        let _ = crate::qt::set_visible(hwnd, true);
    }
}

// ---------------------------------------------------------------------------------------
// Viewport and surface.

pub const IID_ID3D11_DEVICE: Guid = Guid(
    0xdb6f6ddb,
    0xac77,
    0x4e88,
    [0x82, 0x53, 0x81, 0x9d, 0xf9, 0xbb, 0xf1, 0x40],
);
const IID_IDXGI_DEVICE: Guid = Guid(
    0x54ec77fa,
    0x1377,
    0x44e6,
    [0x8c, 0x32, 0x88, 0xfd, 0x5f, 0x44, 0xc8, 0x4c],
);
const IID_IDXGI_KEYED_MUTEX: Guid = Guid(
    0x9d8e1289,
    0xd7b3,
    0x465f,
    [0x81, 0x26, 0x25, 0x0e, 0x34, 0x9a, 0xf8, 0x5d],
);
const IID_IDXGI_RESOURCE1: Guid = Guid(
    0x30961379,
    0x4609,
    0x4a41,
    [0x99, 0x8e, 0x54, 0xfe, 0x56, 0x7e, 0xe0, 0xc1],
);
const DXGI_FORMAT_R8G8B8A8_UNORM: u32 = 28;
const DXGI_FORMAT_B8G8R8A8_UNORM: u32 = 87;
const DXGI_PRESENT_TEST: u32 = 1;
const BIND_SHADER_RESOURCE: u32 = 0x8;
const BIND_RENDER_TARGET: u32 = 0x20;
const MISC_SHARED_KEYEDMUTEX: u32 = 0x100;
const MISC_SHARED_NTHANDLE: u32 = 0x800;
const DXGI_SHARED_RESOURCE_READ_WRITE: u32 = 0x8000_0001;
/// How long the engine waits for the consumer to give a surface back, and for one that is late.
const ACQUIRE_MS: [u32; 2] = [5000, 50];
const WAIT_TIMEOUT: HRESULT = 0x102;
/// Presents at another size before a frame request fails.
const RESIZE_PRESENTS: u32 = 240;

/// The engine's edit/client viewport and Play Solo MDI server viewport object names.
const VIEWPORT_WIDGET: &str = "HiddenEngineWidget";
const SERVER_VIEWPORT_WIDGET: &str = "PlaySoloServerView";

static GENERATION: AtomicU64 = AtomicU64::new(0);
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// What a bridged chain draws: the primary viewport, Play Solo's server viewport, or a
/// plugin `PluginGui` by its relay id (`edit_user_Renium.rbxm_ReniumStatus`).
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Viewport,
    ServerViewport,
    Widget(String),
}

fn is_viewport(target: &Target) -> bool {
    matches!(target, Target::Viewport | Target::ServerViewport)
}

fn select_viewport_target(server_focused: bool, has_server_chain: bool) -> Target {
    if server_focused && has_server_chain {
        Target::ServerViewport
    } else {
        Target::Viewport
    }
}

fn active_viewport_target(table: &[Entry]) -> Target {
    let has_server = table
        .iter()
        .any(|e| e.target == Target::ServerViewport && e.chain != 0 && e.hwnd != 0);
    select_viewport_target(crate::luau::server_focused(), has_server)
}

fn focus_viewport<'a>(table: &'a mut [Entry], target: &Target) -> Option<&'a mut Entry> {
    let index = table.iter().position(|e| &e.target == target)?;
    let other = table
        .iter_mut()
        .find(|e| is_viewport(&e.target) && &e.target != target);
    let switching = other.is_some();
    let pending = other.and_then(|e| e.request.take());
    let active = &mut table[index];
    if pending.is_some() {
        active.request = pending;
        active.wait_input = active.input_seq;
        active.misses = 0;
    }
    if switching && let Some(s) = active.surface.as_mut().filter(|s| s.shared) {
        s.generation = GENERATION.fetch_add(1, Relaxed) + 1;
        s.shared = false;
    }
    Some(active)
}

pub fn active_viewport() -> Target {
    active_viewport_target(&TABLE.lock().unwrap())
}

/// A plugin gui's engine widget: a `QEngineWidget` named by its relay, `<dm>_<plugin>_<gui>`.
fn plugin_widget(class: &str, name: &str) -> bool {
    class == "RBX::Studio::QEngineWidget" && (name.contains("_user_") || name.contains("_cloud_"))
}

struct Surface {
    texture: Raw,
    mutex: Raw,
    /// The bridge's NT handle; the consumer gets its own duplicate once.
    handle: isize,
    generation: u64,
    width: u32,
    height: u32,
    format: u32,
    luid: u64,
    /// The bridge holds key 0, or this surface never leaves its device.
    held: bool,
    /// The consumer did not give it back in time. What is drawn meanwhile is not shown.
    late: bool,
    /// The handle went to the consumer.
    shared: bool,
}

// SAFETY: COM pointers used only on the engine's main thread; the mutex orders access.
unsafe impl Send for Surface {}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: references this surface owns.
        unsafe {
            release(self.mutex);
            release(self.texture);
            if self.handle != 0 {
                windows_sys::Win32::Foundation::CloseHandle(self.handle as _);
            }
        }
    }
}

/// One bridged surface: its chain and window while the engine has them, the shared surface
/// of the chain's current size and the pending frame request.
struct Entry {
    target: Target,
    chain: usize,
    hwnd: usize,
    surface: Option<Surface>,
    request: Option<u64>,
    width: u32,
    height: u32,
    /// Pixels to a unit that its interface is laid out in.
    scale: f32,
    misses: u32,
    steps: u32,
    skip_presents: u8,
    /// After how many more steps the engine has surely handled the last click, or the text sent
    /// last: one that is going on may have looked for input before that came.
    clicked: u8,
    typed: u8,
    /// Counts down in the same way after a key with Ctrl.
    commanded: u8,
    click_until: u64,
    visible: bool,
    resize_queued: bool,
    input_seq: u64,
    applied_seq: u64,
    wait_input: u64,
    /// The frontend knows that the widget changed since it last asked for a frame.
    stale: bool,
    /// A plugin widget's dock title, as Studio shows it.
    title: Option<String>,
    initial_dock: Option<(WidgetKind, [u32; 2])>,
    after_step: Vec<crate::plugins::Input>,
}

impl Entry {
    /// Inputs wait, and the step they waited for is over.
    fn due(&self, now: u64) -> bool {
        self.clicked == 0
            && self.typed == 0
            && self.commanded == 0
            && now >= self.click_until
            && !self.after_step.is_empty()
    }
}

static TABLE: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

fn find(table: &mut [Entry], chain: Raw) -> Option<&mut Entry> {
    table
        .iter_mut()
        .find(|e| e.chain != 0 && e.chain == chain as usize)
}

/// The scale of the display, until the frontend says which one its window is on. Without a window
/// a pixel is a unit.
fn display_scale() -> f32 {
    if crate::headless::on() {
        return 1.;
    }
    // SAFETY: no preconditions.
    unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForSystem() as f32 / 96. }
}

/// The entry for `target`, created on first use.
fn entry<'a>(table: &'a mut Vec<Entry>, target: &Target) -> &'a mut Entry {
    let i = match table.iter().position(|e| &e.target == target) {
        Some(i) => i,
        None => {
            table.push(Entry {
                target: target.clone(),
                chain: 0,
                hwnd: 0,
                surface: None,
                request: None,
                width: 0,
                height: 0,
                scale: display_scale(),
                misses: 0,
                steps: 0,
                skip_presents: 0,
                clicked: 0,
                typed: 0,
                commanded: 0,
                click_until: 0,
                visible: true,
                resize_queued: false,
                input_seq: 0,
                applied_seq: 0,
                wait_input: 0,
                stale: false,
                title: None,
                initial_dock: None,
                after_step: Vec::new(),
            });
            table.len() - 1
        }
    };
    &mut table[i]
}

pub fn note_input(target: &Target) -> u64 {
    let mut table = TABLE.lock().unwrap();
    let e = entry(&mut table, target);
    e.input_seq += 1;
    e.steps = e.steps.max(4);
    e.input_seq
}

pub fn finish_input(target: &Target, seq: u64, skip: u8, hold_keys_ms: u64) {
    let wake_now = {
        let mut table = TABLE.lock().unwrap();
        table
            .iter_mut()
            .find(|e| &e.target == target)
            .is_some_and(|e| {
                e.applied_seq = e.applied_seq.max(seq);
                e.skip_presents = e.skip_presents.max(skip);
                if hold_keys_ms > 0 {
                    e.clicked = 2;
                    e.click_until = e.click_until.max(clock() + hold_keys_ms);
                }
                e.steps = e.steps.max(4);
                e.applied_seq >= e.input_seq
            })
    };
    if wake_now {
        wake();
    }
}

/// The input, if it may go to the engine now. In one step the engine handles keys before text and a
/// click last, and forgets Ctrl+A when a letter follows it: what would overtake waits for the next
/// step, and all that follows it too.
pub fn in_order(input: crate::plugins::Input) -> Option<crate::plugins::Input> {
    const CTRL: u8 = 2;
    use renium_ipc::PluginInputEvent::*;
    let mut table = TABLE.lock().unwrap();
    let Some(e) = table.iter_mut().find(|e| e.target == input.target) else {
        return Some(input);
    };
    let text = input.text.chars().any(|c| !c.is_control());
    let late = match input.event {
        Pointer { .. } | Wheel { .. } | Leave => false,
        _ if !e.after_step.is_empty() => true,
        Key { .. } | Text(_) | Compose(_) if e.clicked > 0 || clock() < e.click_until => true,
        Key { down, mods, .. } if e.commanded > 0 && down && mods & CTRL == 0 => true,
        Text(_) if e.commanded > 0 => true,
        Key { down, .. } | Button { down, .. } => down && !text && e.typed > 0,
        _ => false,
    };
    if late {
        e.after_step.push(input);
        return None;
    }
    if text {
        e.typed = 2;
    } else if matches!(input.event, Key { down: true, mods, .. } if mods & CTRL != 0) {
        e.commanded = 2;
    }
    Some(input)
}

/// The engine has handled all input so far. It takes keys and text only when it draws, before
/// `PreRender` (0x5355290); `Heartbeat` keeps a beat of its own.
pub fn input_handled() {
    let now = clock();
    let mut due = false;
    for e in TABLE.lock().unwrap().iter_mut() {
        for steps in [&mut e.clicked, &mut e.typed, &mut e.commanded] {
            *steps = steps.saturating_sub(1);
        }
        due |= e.due(now);
    }
    // They leave their queue on the main thread, where the next input looks for them.
    if due && let Err(e) = crate::qt::on_main(send_waiting) {
        trace::fault(code::QT, &format!("input: {e}"));
    }
}

fn send_waiting() {
    let now = clock();
    let due: Vec<_> = (TABLE.lock().unwrap().iter_mut())
        .filter(|e| e.due(now))
        .flat_map(|e| std::mem::take(&mut e.after_step))
        .collect();
    due.into_iter().for_each(crate::plugins::send_input);
}

/// A plugin changed its open gui, or with no id what it shows over the 3D view: tell the
/// frontend, once for every frame it asks for.
pub fn widget_changed(id: &str) {
    let told = (TABLE.lock().unwrap().iter_mut())
        .find(|e| match &e.target {
            Target::Widget(w) => w == id,
            target => id.is_empty() && *target == Target::Viewport,
        })
        .is_none_or(|e| std::mem::replace(&mut e.stale, true));
    if !told {
        crate::luau::reply(0, Message::PluginWidgetChanged(id));
    }
}

/// A plugin drew something that any of its guis may show.
pub fn widgets_changed() {
    for (id, _) in titles() {
        widget_changed(&id);
    }
}

fn wake_if_ready(target: &Target) {
    let ready = TABLE
        .lock()
        .unwrap()
        .iter()
        .find(|e| &e.target == target)
        .is_none_or(|e| e.applied_seq >= e.wait_input || !e.after_step.is_empty());
    if ready {
        wake();
    }
}

/// Plugin widgets with a chain: relay id and dock title.
pub fn titles() -> Vec<(String, String)> {
    let table = TABLE.lock().unwrap();
    table
        .iter()
        .filter_map(|e| match &e.target {
            Target::Widget(id) if e.hwnd != 0 => Some((id.clone(), e.title.clone()?)),
            _ => None,
        })
        .collect()
}

/// Read the titles of widgets that have none yet: a relay titles its dock after creating
/// it. Main thread.
fn title_widgets() {
    let mut changed = Vec::new();
    for e in TABLE.lock().unwrap().iter_mut() {
        if let Target::Widget(id) = &e.target
            && e.hwnd != 0
            && e.title.as_ref().is_none_or(String::is_empty)
        {
            let w = crate::qt::find(e.hwnd);
            if w != 0 {
                let panel = crate::qt::parent(w);
                let title = crate::qt::window_title(panel).unwrap_or_default();
                if e.title.as_ref() != Some(&title) {
                    changed.push(id.clone());
                    e.initial_dock = initial_dock(panel, w);
                    if e.initial_dock.is_some() {
                        let _ = crate::qt::no_minimum(panel);
                    }
                    line(format_args!("frame: widget {title:?} {:?}", e.initial_dock));
                    e.title = Some(title);
                }
            }
        }
    }
    if !changed.is_empty() {
        crate::luau::widget_titles_changed();
    }
    // A panel's picture may have been asked for and refused before its window was there.
    changed.iter().for_each(|id| widget_changed(id));
}

// The relay has already applied DockWidgetPluginGuiInfo and Studio's saved
// state. Read the resulting panel before any shell resize reaches the engine.
fn initial_dock(panel: usize, widget: usize) -> Option<(WidgetKind, [u32; 2])> {
    use crate::qt::bind_dyn;
    let inherits: unsafe extern "C" fn(usize, *const i8) -> bool =
        bind_dyn("Qt5Core.dll", "?inherits@QObject@@QEBA_NPEBD@Z").ok()?;
    let floating: unsafe extern "C" fn(usize) -> bool = bind_dyn(
        "QtitanDocking.dll",
        "?isFloat@DockWidgetPanel@Qtitan@@QEBA_NXZ",
    )
    .ok()?;
    let area: unsafe extern "C" fn(usize) -> u32 = bind_dyn(
        "QtitanDocking.dll",
        "?relativeArea@DockWidgetPanel@Qtitan@@QEBA?AW4DockPanelArea@2@XZ",
    )
    .ok()?;
    let min_w: unsafe extern "C" fn(usize) -> u32 =
        bind_dyn("Qt5Widgets.dll", "?minimumWidth@QWidget@@QEBAHXZ").ok()?;
    let min_h: unsafe extern "C" fn(usize) -> u32 =
        bind_dyn("Qt5Widgets.dll", "?minimumHeight@QWidget@@QEBAHXZ").ok()?;
    let rect: unsafe extern "C" fn(usize) -> *const [i32; 4] =
        bind_dyn("Qt5Widgets.dll", "?geometry@QWidget@@QEBAAEBVQRect@@XZ").ok()?;
    // SAFETY: main thread, live QObject, check its class before calling the
    // dock-specific method. QRect's right and bottom coordinates are inclusive.
    unsafe {
        if panel == 0 || !inherits(panel, c"Qtitan::DockWidgetPanel".as_ptr()) {
            return None;
        }
        let kind = if floating(panel) {
            // The shell wants the outer window. Headless draws just its contents.
            let [l, t, r, b] = *rect(if crate::headless::on() { widget } else { panel });
            WidgetKind::Floating([(r - l + 1).max(1) as u32, (b - t + 1).max(1) as u32])
        } else {
            // DockPanelManager::dockPanelAreaToFixedLayoutArea (West/East/North/South).
            match area(panel) {
                2 => WidgetKind::Right,
                4 => WidgetKind::Top,
                8 => WidgetKind::Bottom,
                _ => WidgetKind::Dock,
            }
        };
        Some((
            kind,
            [
                min_w(widget).max(min_w(panel)),
                min_h(widget).max(min_h(panel)),
            ],
        ))
    }
}

pub fn widget_dock(id: &str) -> Option<(WidgetKind, [u32; 2])> {
    TABLE
        .lock()
        .unwrap()
        .iter()
        .find(|e| matches!(&e.target, Target::Widget(key) if key == id))?
        .initial_dock
}

/// The window of `target`'s engine widget, while it has a chain.
pub fn window(target: &Target) -> Option<usize> {
    let table = TABLE.lock().unwrap();
    table
        .iter()
        .find(|e| {
            let there = e.chain != 0 || RENEWING.load(Relaxed) || crate::headless::on();
            &e.target == target && e.hwnd != 0 && there
        })
        .map(|e| e.hwnd)
}

/// What the engine's widget `w` shows.
pub fn target(w: usize) -> Option<Target> {
    let table = TABLE.lock().unwrap();
    let shown = |e: &&Entry| e.hwnd != 0 && crate::qt::find(e.hwnd) == w;
    table.iter().find(shown).map(|e| e.target.clone())
}

/// How many pixels a unit has in the widget of `hwnd`.
pub fn scale(hwnd: usize) -> f32 {
    let table = TABLE.lock().unwrap();
    table
        .iter()
        .find(|e| e.hwnd == hwnd)
        .map_or(1., |e| e.scale)
}

/// A chain the engine created for `hwnd`. Main thread.
pub fn adopt(chain: Raw, hwnd: usize) {
    let target = match crate::qt::widget(hwnd) {
        Ok(Some((_, name))) if name == VIEWPORT_WIDGET => Some(Target::Viewport),
        Ok(Some((_, name))) if name == SERVER_VIEWPORT_WIDGET => Some(Target::ServerViewport),
        Ok(Some((class, name))) if plugin_widget(&class, &name) => Some(Target::Widget(name)),
        Ok(_) => None,
        Err(e) => trace::fault(code::QT, &format!("frame: {e}")),
    };
    let mut table = TABLE.lock().unwrap();
    let target = target.or_else(|| {
        table
            .iter()
            .find(|e| e.hwnd == hwnd)
            .map(|e| e.target.clone())
    });
    // Other chains (the start page, built-in dialogs) render and are discarded.
    let Some(target) = target else { return };
    let vp_size = (target == Target::ServerViewport)
        .then(|| {
            table
                .iter()
                .find(|e| e.target == Target::Viewport)
                .map(|e| (e.width, e.height))
        })
        .flatten();
    let e = entry(&mut table, &target);
    e.resize_queued = false;
    // The engine applies the scale as it binds the gui to its picture, before the first frame,
    // which is before the frontend has asked for one.
    if e.hwnd != hwnd && e.scale != 1. {
        crate::qt::set_scale(hwnd, e.scale);
    }
    (e.chain, e.hwnd, e.surface, e.visible) = (chain as usize, hwnd, None, true);
    if let Some((vw, vh)) = vp_size
        && vw != 0
        && vh != 0
        && (e.width == 0 || e.height == 0)
    {
        (e.width, e.height) = (vw, vh);
    }
    let (w, h) = (e.width, e.height);
    if target == Target::ServerViewport && crate::luau::server_focused() {
        let _ = focus_viewport(&mut table, &target);
    }
    drop(table);
    if target == Target::Viewport {
        unsafe { remember_device(chain) };
    } else if matches!(target, Target::Widget(_))
        && let Err(e) = crate::qt::shrink_login_page()
    {
        // The panel is docked next.
        trace::fault(code::QT, &format!("frame: {e}"));
    }
    if let Err(e) = crate::qt::install_app_filter(filter) {
        trace::fault(code::QT, &format!("frame: {e}"));
    }
    // Frame requests are in device pixels; the widgets must be laid out in them.
    match crate::qt::device_pixel_ratio(hwnd) {
        Ok(1.0) => {}
        Ok(r) => trace::fault(
            code::QT,
            &format!("frame: {target:?}'s device pixel ratio is {r}, not 1"),
        ),
        Err(e) => trace::fault(code::QT, &format!("frame: {e}")),
    }
    line(format_args!(
        "frame: {target:?} chain {chain:?} on window {hwnd:#x}"
    ));
    if w != 0
        && h != 0
        && let Err(e) = crate::qt::set_fixed_size(hwnd, w, h)
    {
        trace::fault(code::QT, &format!("frame: {e}"));
    }
}

/// The engine made a view on `hwnd` that has no chain: gate its frames. Main thread.
pub fn place(hwnd: usize) {
    let target = match crate::qt::widget(hwnd) {
        Ok(Some((_, name))) if name == SERVER_VIEWPORT_WIDGET => Target::ServerViewport,
        Ok(_) => Target::Viewport,
        Err(e) => trace::fault(code::QT, &format!("frame: {e}")),
    };
    let (w, h) = crate::headless::size().unwrap();
    {
        let mut table = TABLE.lock().unwrap();
        let e = entry(&mut table, &target);
        (e.hwnd, e.width, e.height) = (hwnd, w, h);
        (e.chain, e.surface) = (0, None);
    }
    if let Err(e) = crate::qt::install_app_filter(filter) {
        trace::fault(code::QT, &format!("frame: {e}"));
    }
}

/// A plugin's panel is on `hwnd`, and nobody draws it yet. Main thread.
pub fn place_panel(hwnd: usize) {
    let Ok(Some((class, name))) = crate::qt::widget(hwnd) else {
        return;
    };
    if !plugin_widget(&class, &name) {
        return;
    }
    let mut table = TABLE.lock().unwrap();
    let e = entry(&mut table, &Target::Widget(name));
    (e.hwnd, e.scale) = (hwnd, 1.);
    drop(table);
    // The relay creates a 100 by 100 placeholder before it applies the plugin's
    // layout. Fixing its size here would prevent that layout from taking effect.
    if let Err(e) = crate::qt::on_main(move || size_panel(hwnd)) {
        trace::fault(code::QT, &format!("frame: {e}"));
    }
}

fn size_panel(hwnd: usize) {
    let size = {
        let mut table = TABLE.lock().unwrap();
        let Some(e) = table
            .iter_mut()
            .find(|e| e.hwnd == hwnd && matches!(e.target, Target::Widget(_)))
        else {
            return;
        };
        if e.width == 0 {
            let w = crate::qt::find(hwnd);
            if w == 0 {
                return;
            }
            [e.width, e.height] = match initial_dock(crate::qt::parent(w), w) {
                Some((WidgetKind::Floating(size), _)) => size,
                _ => [400, 600],
            };
        }
        (e.width, e.height)
    };
    if let Err(e) = crate::qt::set_fixed_size(hwnd, size.0, size.1) {
        trace::fault(code::QT, &format!("frame: {e}"));
    }
}

/// The server's side of a test ended with its view on `hwnd`, or a panel was closed: the next picture
/// is not of that one.
pub fn gone(hwnd: usize) -> Option<String> {
    let mut table = TABLE.lock().unwrap();
    let e = table.iter_mut().find(|e| e.hwnd == hwnd)?;
    e.hwnd = 0;
    match &e.target {
        Target::Widget(id) => Some(id.clone()),
        _ => None,
    }
}

/// How large the panel `id` was drawn.
pub fn panel_size(id: &str) -> [u32; 2] {
    let table = TABLE.lock().unwrap();
    let of = |e: &&Entry| matches!(&e.target, Target::Widget(of) if of == id);
    table
        .iter()
        .find(of)
        .map_or([0; 2], |e| [e.width, e.height])
}

/// Draw the panel `id` at `width` by `height`, or as large as it is, for `request`, which
/// `headless::drawn` answers. Main thread.
pub fn capture_panel(request: u64, id: &str, width: u32, height: u32) -> Result<(), String> {
    let target = Target::Widget(id.into());
    let hwnd = window(&target).ok_or_else(|| format!("the panel {id} is not open"))?;
    let (_, view) = on_view()?;
    crate::headless::attach_panel(view, hwnd)?;
    let table = TABLE.lock().unwrap();
    let e = table.iter().find(|e| e.target == target);
    let e = e.ok_or_else(|| format!("the panel {id} is not open"))?;
    let or = |asked, is| if asked == 0 { is } else { asked };
    let size = (or(width, e.width), or(height, e.height), 1.);
    begin_frame(table, target, Some(request), size);
    Ok(())
}

/// The size the viewport on `hwnd` is to have. Studio's own answer is the widget's, which has no
/// say while the window is hidden.
pub fn wanted_size(hwnd: usize) -> Option<(u32, u32)> {
    let table = TABLE.lock().unwrap();
    let e = table.iter().find(|e| e.hwnd == hwnd)?;
    Some((e.width, e.height))
}

pub(crate) fn on_view() -> Result<(Target, usize), String> {
    viewed(&TABLE.lock().unwrap()).ok_or_else(|| "no place is open".into())
}

/// The viewport on view, drawn or not.
fn viewed(table: &[Entry]) -> Option<(Target, usize)> {
    let find = |t: Target| table.iter().find(|e| e.target == t && e.hwnd != 0);
    find(Target::ServerViewport)
        .filter(|_| crate::luau::server_focused())
        .or_else(|| find(Target::Viewport))
        .map(|e| (e.target.clone(), e.hwnd))
}

/// A viewer opened: the viewport needs its renderer. Main thread.
pub fn show() {
    if let Err(e) = on_view().and_then(|(_, hwnd)| crate::headless::attach(hwnd)) {
        line(format_args!("headless: {e}"));
    }
}

/// Give the viewport on view its renderer and draw it at `width` by `height` for `request`,
/// which `headless::drawn` answers. One that is being drawn goes on as it is. Main thread.
pub fn capture(request: u64, width: u32, height: u32) -> Result<(), String> {
    let (target, hwnd) = on_view()?;
    // One that is being drawn may have come from a view that closed, and have no renderer here.
    crate::headless::attach(hwnd)?;
    // One that only a script waits for (0) gives way to the size of another.
    let drawing = entry(&mut TABLE.lock().unwrap(), &target).request;
    if drawing.is_some_and(|other| other != 0) {
        return Ok(());
    }
    let (width, height) = crate::headless::picture_size(hwnd, width, height)?;
    begin_frame(
        TABLE.lock().unwrap(),
        target,
        Some(request),
        (width, height, 1.),
    );
    Ok(())
}

static RENEWING: AtomicBool = AtomicBool::new(false);

/// All chains go and come back on the same windows meanwhile, with what was asked of them.
pub fn renewing(on: bool) {
    RENEWING.store(on, Relaxed);
}

/// Draw the viewport on view for `headless::drawn`, in the size it has. One that was never on the screen
/// gets `width` by `height`. Main thread.
pub fn film(width: u32, height: u32) -> Result<(), String> {
    let (target, hwnd) = on_view()?;
    let mut table = TABLE.lock().unwrap();
    let e = entry(&mut table, &target);
    if e.width == 0 || e.height == 0 {
        (e.width, e.height) = (width, height);
    }
    let (w, h) = (e.width, e.height);
    let resize = (e.surface.as_ref()).is_none_or(|s| (s.width, s.height) != (w, h));
    drop(table);
    ensure_visible(&target);
    if resize {
        crate::qt::set_fixed_size(hwnd, w, h)?;
    }
    wake();
    Ok(())
}

pub const NOT_SHOWN: &str = "the window does not show the panel";

/// Draw a panel that the window shows, as large as it is there. Main thread.
pub fn film_panel(id: &str) -> Result<(), String> {
    let target = Target::Widget(id.into());
    let shown = |e: &Entry| e.target == target && e.surface.is_some();
    if !TABLE.lock().unwrap().iter().any(shown) {
        return Err(NOT_SHOWN.into());
    }
    ensure_visible(&target);
    wake();
    Ok(())
}

/// The id of the panel, or nothing for a view.
fn panel_of(target: &Target) -> &str {
    match target {
        Target::Widget(id) => id,
        _ => "",
    }
}

/// The chain's last reference is gone. A closed plugin widget leaves no entry behind.
pub fn released(chain: Raw) {
    let mut table = TABLE.lock().unwrap();
    let Some(i) = table.iter().position(|e| e.chain == chain as usize) else {
        return;
    };
    let e = &mut table[i];
    // Without a picture wanted, the server's side has no renderer either.
    if e.target == Target::Viewport || RENEWING.load(Relaxed) || crate::headless::on() {
        (e.chain, e.surface, e.skip_presents) = (0, None, 0);
        return;
    }
    if e.target == Target::ServerViewport {
        let _ = focus_viewport(&mut table, &Target::Viewport);
    }
    let e = table.swap_remove(i);
    drop(table);
    if matches!(e.target, Target::Widget(_)) {
        for req in e
            .request
            .into_iter()
            .chain(e.after_step.into_iter().map(|input| input.request))
        {
            fault(req, "plugin widget closed");
        }
        PURGE_WIDGET.store(true, Release);
        trimmer_thread().unpark();
    }
}

pub fn resizing(chain: Raw) {
    if let Some(e) = find(&mut TABLE.lock().unwrap(), chain) {
        e.resize_queued = false;
        // ResizeBuffers can precede the GUI layout by one present. Even the
        // first plugin request resizes a relay that has already drawn at its
        // Studio size, before it had a shared surface.
        let stale = match e.target {
            Target::Viewport | Target::ServerViewport => e.surface.is_some(),
            Target::Widget(_) => e.request.is_some(),
        };
        e.surface = None;
        if stale {
            e.skip_presents = e.skip_presents.max(1);
        }
    }
}

/// A bridged chain's buffer: the shared surface, created at the chain's current size.
pub fn buffer(chain: Raw, index: u32, iid: *const Guid, out: *mut Raw) -> Option<HRESULT> {
    let mut table = TABLE.lock().unwrap();
    let e = find(&mut table, chain)?;
    if index != 0 {
        return Some(crate::d3d::E_INVALIDARG);
    }
    let mut closed = false;
    if e.surface.is_none() {
        closed = e.target == Target::Viewport && PLAY_CLOSING.swap(false, AcqRel);
        if closed {
            PLAY_STOPPED.store(false, Release);
        }
        if e.width == 0 {
            drop(table);
            finish_play_close(closed);
            return None;
        }
        #[repr(C, align(8))]
        struct Desc([u32; 18]);
        let desc = &mut Desc([0; 18]).0;
        let get_desc: unsafe extern "system" fn(Raw, *mut u32) -> HRESULT =
            unsafe { std::mem::transmute(slot(chain, 12)) };
        let hr = unsafe { get_desc(chain, desc.as_mut_ptr()) };
        if hr < 0 {
            trace::fault(
                code::D3D,
                &format!("frame: IDXGISwapChain::GetDesc -> {hr:#x}"),
            );
        }
        if (desc[0], desc[1]) != (e.width, e.height) {
            let resize = (!e.resize_queued && e.hwnd != 0).then(|| {
                e.resize_queued = true;
                (e.hwnd, e.width, e.height)
            });
            drop(table);
            finish_play_close(closed);
            if let Some((hwnd, w, h)) = resize {
                let _ = crate::qt::on_main(move || {
                    let _ = crate::qt::set_fixed_size(hwnd, w, h);
                });
            }
            return None;
        }
        match unsafe { create(chain, desc) } {
            Ok(s) => e.surface = Some(s),
            Err(error) if GENERATION.load(Relaxed) == 0 => trace::fault(code::D3D, &error),
            // The device was lost since. The engine makes another.
            Err(error) => {
                line(format_args!("{error}"));
                drop(table);
                finish_play_close(closed);
                return None;
            }
        }
    }
    let s = e.surface.as_ref().unwrap();
    let qi: unsafe extern "system" fn(Raw, *const Guid, *mut Raw) -> HRESULT =
        unsafe { std::mem::transmute(slot(s.texture, 0)) };
    let hr = unsafe { qi(s.texture, iid, out) };
    drop(table);
    finish_play_close(closed);
    Some(hr)
}

unsafe fn create(chain: Raw, desc: &[u32; 18]) -> Result<Surface, String> {
    let (width, height, format) = (desc[0], desc[1], desc[4]);
    if !matches!(
        format,
        DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM
    ) {
        return Err(format!("frame: surface format {format} is not bridged"));
    }
    let mut device = std::ptr::null_mut();
    let get_device: unsafe extern "system" fn(Raw, *const Guid, *mut Raw) -> HRESULT =
        unsafe { std::mem::transmute(slot(chain, 7)) };
    let hr = unsafe { get_device(chain, &IID_ID3D11_DEVICE, &mut device) };
    if hr < 0 {
        return Err(format!("frame: GetDevice -> {hr:#x}"));
    }
    let luid = match unsafe { adapter_luid(device) } {
        Ok(l) => l,
        Err(e) => {
            unsafe { release(device) };
            return Err(e);
        }
    };
    if let Some(want) = crate::d3d::wanted_luid()
        && want != luid
        && GENERATION.load(Relaxed) == 0
    {
        unsafe { release(device) };
        return Err(format!(
            "frame: the engine renders on adapter {luid}, not RENIUM_ADAPTER_LUID {want}"
        ));
    }
    // Headless reads the texture on the same device. Some drivers cannot export a
    // texture as large as they can draw.
    let local = crate::headless::no_shell();
    // D3D11_TEXTURE2D_DESC: Width, Height, MipLevels, ArraySize, Format, SampleDesc{Count,
    // Quality}, Usage, BindFlags, CPUAccessFlags, MiscFlags.
    let tdesc = [
        width,
        height,
        1,
        1,
        format,
        1,
        0,
        0,
        BIND_RENDER_TARGET | BIND_SHADER_RESOURCE,
        0,
        if local {
            0
        } else {
            MISC_SHARED_NTHANDLE | MISC_SHARED_KEYEDMUTEX
        },
    ];
    let create_texture: unsafe extern "system" fn(Raw, *const u32, *const u8, *mut Raw) -> HRESULT =
        unsafe { std::mem::transmute(slot(device, 5)) };
    let mut texture = std::ptr::null_mut();
    let hr = unsafe { create_texture(device, tdesc.as_ptr(), std::ptr::null(), &mut texture) };
    unsafe { release(device) };
    if hr < 0 {
        return Err(format!(
            "frame: CreateTexture2D {width}x{height} -> {hr:#x}"
        ));
    }
    let mut surface = Surface {
        texture,
        mutex: std::ptr::null_mut(),
        handle: 0,
        generation: 0,
        width,
        height,
        format,
        luid,
        held: local,
        late: false,
        shared: false,
    };
    if !local {
        unsafe { export(&mut surface)? };
    }
    let generation = GENERATION.fetch_add(1, Relaxed) + 1;
    surface.generation = generation;
    // The engine draws into the buffer as soon as it has it.
    unsafe { surface.acquire(Instant::now()) };
    line(format_args!(
        "frame: surface generation {generation} {width}x{height} format {format} adapter {luid}"
    ));
    Ok(surface)
}

unsafe fn export(surface: &mut Surface) -> Result<(), String> {
    let texture = surface.texture;
    surface.mutex = unsafe { query(texture, &IID_IDXGI_KEYED_MUTEX) }
        .ok_or("frame: shared texture has no IDXGIKeyedMutex")?;
    let resource = unsafe { query(texture, &IID_IDXGI_RESOURCE1) }
        .ok_or("frame: shared texture has no IDXGIResource1")?;
    let create_handle: unsafe extern "system" fn(
        Raw,
        *const u8,
        u32,
        *const u16,
        *mut isize,
    ) -> HRESULT = unsafe { std::mem::transmute(slot(resource, 13)) };
    let hr = unsafe {
        create_handle(
            resource,
            std::ptr::null(),
            DXGI_SHARED_RESOURCE_READ_WRITE,
            std::ptr::null(),
            &mut surface.handle,
        )
    };
    unsafe { release(resource) };
    if hr < 0 {
        return Err(format!("frame: CreateSharedHandle -> {hr:#x}"));
    }
    Ok(())
}

/// `((HighPart as u64) << 32) | LowPart` of the adapter `device` runs on.
pub unsafe fn adapter_luid(device: Raw) -> Result<u64, String> {
    let dxgi =
        unsafe { query(device, &IID_IDXGI_DEVICE) }.ok_or("frame: device is not a DXGI device")?;
    let get_adapter: unsafe extern "system" fn(Raw, *mut Raw) -> HRESULT =
        unsafe { std::mem::transmute(slot(dxgi, 7)) };
    let mut adapter = std::ptr::null_mut();
    let hr = unsafe { get_adapter(dxgi, &mut adapter) };
    unsafe { release(dxgi) };
    if hr < 0 {
        return Err(format!("frame: IDXGIDevice::GetAdapter -> {hr:#x}"));
    }
    // DXGI_ADAPTER_DESC: Description[128], 4 x u32, 3 x usize, then the LUID at 296.
    let mut desc = [0u64; 38];
    let get_desc: unsafe extern "system" fn(Raw, *mut u8) -> HRESULT =
        unsafe { std::mem::transmute(slot(adapter, 8)) };
    let hr = unsafe { get_desc(adapter, desc.as_mut_ptr().cast()) };
    unsafe { release(adapter) };
    if hr < 0 {
        return Err(format!("frame: IDXGIAdapter::GetDesc -> {hr:#x}"));
    }
    Ok(desc[37])
}

impl Surface {
    /// Take key 0. False if the consumer still has it and may be waited for. Without it (the
    /// consumer hangs or is gone, the device was lost) the engine goes on, for ending it would
    /// lose the unsaved changes.
    unsafe fn acquire(&mut self, since: Instant) -> bool {
        if self.held {
            return true;
        }
        let acquire_sync: unsafe extern "system" fn(Raw, u64, u32) -> HRESULT =
            unsafe { std::mem::transmute(slot(self.mutex, 8)) };
        let hr = unsafe { acquire_sync(self.mutex, 0, ACQUIRE_MS[1]) };
        let wait = since.elapsed();
        if hr == WAIT_TIMEOUT && wait.as_millis() < ACQUIRE_MS[usize::from(self.late)].into() {
            return false;
        }
        if wait.as_millis() > 0 {
            line(format_args!("frame: acquire {} {wait:?}", self.generation));
        }
        self.held = hr == 0;
        if !self.held && !self.late {
            line(format_args!(
                "frame: key 0 of generation {} is late ({hr:#x})",
                self.generation
            ));
        }
        self.late = !self.held;
        true
    }

    unsafe fn release_to_consumer(&mut self) -> Result<(), String> {
        let release_sync: unsafe extern "system" fn(Raw, u64) -> HRESULT =
            unsafe { std::mem::transmute(slot(self.mutex, 9)) };
        let hr = unsafe { release_sync(self.mutex, 1) };
        if hr < 0 {
            return Err(format!("frame: ReleaseSync(1) -> {hr:#x}"));
        }
        self.held = false;
        Ok(())
    }

    /// The consumer's copy of the handle, the first time this generation is announced.
    fn share(&mut self) -> Result<Option<u64>, String> {
        if self.shared {
            return Ok(None);
        }
        use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle};
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let parent = crate::LAUNCH.get().expect("launch is set at attach").parent;
        let mut theirs = std::ptr::null_mut();
        // SAFETY: our NT handle into the parent, which granted PROCESS_DUP_HANDLE.
        let ok = unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                self.handle as _,
                parent as _,
                &mut theirs,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        };
        if ok == 0 {
            return Err(format!(
                "frame: DuplicateHandle into the frontend failed ({})",
                std::io::Error::last_os_error()
            ));
        }
        self.shared = true;
        Ok(Some(theirs as u64))
    }
}

/// The frontend has another device and none of the pictures it was given. A surface is made anew
/// for the next frame that is asked for.
pub fn share_again() {
    for e in TABLE.lock().unwrap().iter_mut() {
        e.surface = None;
    }
}

/// Before the engine draws: take key 0 of every surface back from the consumer. Main thread.
fn acquire() {
    let since = Instant::now();
    while !SHUTTING_DOWN.load(Acquire) {
        let mut table = TABLE.lock().unwrap();
        let mut surfaces = table.iter_mut().filter_map(|e| e.surface.as_mut());
        // SAFETY: the surface's own keyed mutex.
        if surfaces.all(|s| unsafe { s.acquire(since) }) {
            return;
        }
        drop(table);
        // Room for `share_again`: what a lost device of the consumer holds never comes back.
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn fault(request: u64, detail: &str) {
    crate::luau::reply(
        request,
        Message::BackendFault {
            code: code::REQUEST,
            detail,
        },
    );
}

/// The engine finished a frame. Main thread.
pub fn present(chain: Raw, flags: u32) -> HRESULT {
    if flags & DXGI_PRESENT_TEST != 0 || SHUTTING_DOWN.load(Acquire) {
        return crate::d3d::S_OK;
    }
    let mut table = TABLE.lock().unwrap();
    let active_vp = active_viewport_target(&table);
    let Some(e) = find(&mut table, chain) else {
        return crate::d3d::S_OK;
    };
    let is_active_vp = is_viewport(&e.target) && e.target == active_vp;
    if is_viewport(&e.target) && !is_active_vp {
        return crate::d3d::S_OK;
    }
    if e.target == Target::Viewport {
        match stop_present_action(
            view_closing(),
            PLAY_STOPPED.load(Acquire),
            &mut e.skip_presents,
        ) {
            StopPresent::NotClosing => {}
            StopPresent::DropFrame => return crate::d3d::S_OK,
            StopPresent::ResumeEdit => {
                let closed = PLAY_CLOSING.swap(false, AcqRel);
                PLAY_STOPPED.store(false, Release);
                drop(table);
                finish_play_close(closed);
                table = TABLE.lock().unwrap();
            }
        }
    }
    let Some(e) = find(&mut table, chain) else {
        return crate::d3d::S_OK;
    };
    if e.skip_presents > 0 {
        line(format_args!("frame: skip {:?}", e.target));
        e.skip_presents -= 1;
        return crate::d3d::S_OK;
    }
    // sync_visibility hid it for this step: the engine draws the frame without the 3D scene.
    if !e.visible {
        return crate::d3d::S_OK;
    }
    let explicit = e.request.is_some();
    let panel = panel_of(&e.target);
    let filming = crate::headless::films(panel);
    let streams =
        is_active_vp && STREAMING.load(Acquire) && !VIEWPORT_HIDDEN.load(Acquire) && can_stream();
    if !(explicit || streams || filming) {
        return crate::d3d::S_OK;
    }
    let request = e.request.unwrap_or(0);
    if explicit && e.applied_seq < e.wait_input {
        line(format_args!("frame: wait {:?}", e.target));
        return crate::d3d::S_OK;
    }
    let size = e.surface.as_ref().map(|s| (s.width, s.height));
    if size != Some((e.width, e.height)) {
        e.misses += 1;
        let (hwnd, w, h) = (e.hwnd, e.width, e.height);
        if explicit && e.misses == RESIZE_PRESENTS {
            e.request = None;
            drop(table);
            let have = size.unwrap_or((0, 0));
            let detail = format!("the surface stayed {}x{}, not {w}x{h}", have.0, have.1);
            fault(request, &detail);
        } else if w != 0 && h != 0 {
            let step = e.misses % 16;
            let target_w = if size.is_none() && step == 1 {
                Some(if w > 1 { w - 1 } else { 2 })
            } else if step == 1 || (size.is_none() && step == 2) {
                Some(w)
            } else {
                None
            };
            drop(table);
            if let Some(tw) = target_w {
                let _ = crate::qt::set_fixed_size(hwnd, tw, h);
            }
        }
        return crate::d3d::S_OK;
    }
    if is_active_vp && crate::headless::bare() {
        return crate::d3d::S_OK;
    }
    let Some(s) = e.surface.as_mut().filter(|s| s.held) else {
        return crate::d3d::S_OK;
    };
    e.misses = 0;
    let bgra = s.format == DXGI_FORMAT_B8G8R8A8_UNORM;
    let panel = panel_of(&e.target);
    if explicit
        && crate::headless::on()
        && let Some(done) = crate::headless::drawn(panel, s.texture, s.width, s.height, bgra)
    {
        if done {
            e.request = None;
            if is_viewport(&e.target) {
                (e.width, e.height) = crate::headless::size().unwrap();
            }
            GATE.lock().unwrap().grace = 0;
        }
        return crate::d3d::S_OK;
    }
    if filming {
        let _ = crate::headless::drawn(panel, s.texture, s.width, s.height, bgra);
        // Nobody else waits for this frame: the picture on the screen stays.
        if !(explicit || streams) {
            return crate::d3d::S_OK;
        }
    }
    if explicit {
        e.request = None;
        e.steps = 0;
    }
    if s.mutex.is_null() {
        return crate::d3d::S_OK;
    }
    // SAFETY: the surface's own keyed mutex, held by the bridge.
    let receiver_handle = match unsafe { s.release_to_consumer() }.and_then(|()| s.share()) {
        Ok(handle) => handle,
        Err(error) => {
            line(format_args!("{error}"));
            return crate::d3d::S_OK;
        }
    };
    let surface = renium_ipc::Surface {
        generation: s.generation,
        receiver_handle,
        adapter_luid: s.luid,
        width: s.width,
        height: s.height,
        dxgi_format: s.format,
        acquire_key: 1,
        release_key: 0,
    };
    let target = e.target.clone();
    let new_surface = receiver_handle.is_some();
    drop(table);
    let sequence = SEQUENCE.fetch_add(1, Relaxed) + 1;
    if trace::enabled() {
        line(format_args!("frame: ready {sequence}"));
    }
    if explicit && target == Target::Viewport {
        ANSWERED.store(true, Relaxed);
    }
    crate::luau::reply(
        request,
        match &target {
            Target::Viewport | Target::ServerViewport => Message::FrameReady { sequence, surface },
            Target::Widget(id) => Message::PluginFrameReady {
                id,
                sequence,
                surface,
            },
        },
    );
    if explicit {
        // The frame was the work: park at the next step unless something else is pending.
        GATE.lock().unwrap().grace = 0;
    }
    if new_surface && !is_viewport(&target) {
        PURGE_WIDGET.store(true, Release);
        trimmer_thread().unpark();
    }
    if is_viewport(&target) && new_surface {
        let _ = crate::qt::on_main(purge_commit);
    }
    crate::d3d::S_OK
}

/// `RequestFrame` and `RequestPluginFrame`: size the target's engine widget, step the engine
/// until it presents at that size, then announce the frame. A newer request supersedes one
/// still pending.
pub fn request(target: Target, request: u64, width: u32, height: u32, scale: f32) {
    if target == Target::Viewport && width == 0 && height == 0 {
        let was_streaming = STREAMING.swap(false, AcqRel);
        if (!VIEWPORT_HIDDEN.swap(true, AcqRel) || was_streaming) && !PAUSED.load(Relaxed) {
            let _ = crate::qt::on_main(purge_commit);
        }
        return;
    }
    if !(1..=16384).contains(&width) || !(1..=16384).contains(&height) {
        return fault(
            request,
            &format!("frame size {width}x{height} is out of range"),
        );
    }
    let mut table = TABLE.lock().unwrap();
    let mut view = (width, height, scale);
    let target = if target == Target::Viewport {
        VIEWPORT_HIDDEN.store(false, Release);
        if can_stream() {
            STREAMING.store(true, Release);
        }
        let mut behind = BEHIND.lock().unwrap();
        if behind.ended == Some(view) {
            view = behind.own;
        } else {
            behind.ended = None;
        }
        drop(behind);
        let vp = entry(&mut table, &Target::Viewport);
        (vp.width, vp.height) = (view.0, view.1);
        let active = active_viewport_target(&table);
        for e in table.iter_mut().filter(|e| is_viewport(&e.target)) {
            e.request = None;
        }
        active
    } else {
        if !table.iter().any(|e| e.target == target && e.hwnd != 0) {
            drop(table);
            return fault(request, &format!("{target:?} is not open"));
        }
        target
    };
    begin_frame(table, target, Some(request), view);
}

/// Width, height and scale.
type View = (u32, u32, f32);

struct Behind {
    /// The view without the simulated device.
    own: View,
    /// The view of the device that ended, until the frontend has heard of its end. A device that
    /// gets its own size is no device to the engine's view either.
    ended: Option<View>,
}

static BEHIND: Mutex<Behind> = Mutex::new(Behind {
    own: (0, 0, 1.),
    ended: None,
});

/// The frontend knows the device: what it asks for from now on counts.
pub fn view_behind(own: View) {
    *BEHIND.lock().unwrap() = Behind { own, ended: None };
}

/// A program that ends a device reads the view's size in the next steps, long before the frontend
/// hears of it and asks for the view's own size.
pub fn device_changed(ended: bool) {
    let mut table = TABLE.lock().unwrap();
    let mut behind = BEHIND.lock().unwrap();
    let own = behind.own;
    let vp = entry(&mut table, &Target::Viewport);
    let now = (vp.width, vp.height, vp.scale);
    if !ended {
        behind.ended = None;
    } else if own.0 != 0 && own != now {
        behind.ended = Some(now);
        drop(behind);
        (vp.width, vp.height) = (own.0, own.1);
        let target = active_viewport_target(&table);
        begin_frame(table, target, None, own);
    }
}

/// Without a `request` the one that waits is answered in the new size.
fn begin_frame(
    mut table: std::sync::MutexGuard<'_, Vec<Entry>>,
    target: Target,
    request: Option<u64>,
    (width, height, scale): View,
) {
    let e = entry(&mut table, &target);
    e.request = request.or(e.request);
    e.stale = false;
    let rescale = e.scale != scale;
    let resize = rescale
        || (e.width, e.height) != (width, height)
        || e.surface
            .as_ref()
            .is_none_or(|s| (s.width, s.height) != (width, height));
    (e.width, e.height, e.scale, e.misses, e.wait_input) = (width, height, scale, 0, e.input_seq);
    let hwnd = (resize && e.chain != 0).then_some(e.hwnd);
    drop(table);
    if let Some(hwnd) = hwnd {
        let resized = crate::qt::on_main(move || {
            if window(&target) != Some(hwnd) {
                return;
            }
            if rescale {
                crate::qt::set_scale(hwnd, scale);
                let _ = crate::qt::set_fixed_size(hwnd, width + 1, height);
            }
            ensure_visible(&target);
            if let Err(e) = crate::qt::set_fixed_size(hwnd, width, height) {
                trace::fault(code::QT, &format!("frame: {e}"));
            }
            wake_if_ready(&target);
        });
        if let Err(e) = resized {
            trace::fault(code::QT, &format!("frame: {e}"));
        }
    } else {
        wake_if_ready(&target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_works_by_itself_keeps_the_viewport_stepping() {
        assert_eq!(update(true, true), Update::Viewport);
        assert_eq!(update(true, false), Update::Hold);
        assert_eq!(update(false, true), Update::Normal);
    }

    #[test]
    fn calls_go_elsewhere_while_their_own_code_stays() {
        use windows_sys::Win32::System::Memory::*;
        type Call = extern "C-unwind" fn(u32) -> u32;
        static OWN: AtomicUsize = AtomicUsize::new(0);
        extern "C-unwind" fn hook(n: u32) -> u32 {
            10 * unsafe { std::mem::transmute::<usize, Call>(OWN.load(Acquire)) }(n)
        }
        let kind = MEM_RESERVE | MEM_COMMIT;
        let page = unsafe { VirtualAlloc(std::ptr::null(), 4096, kind, PAGE_EXECUTE_READ) };
        let put = |at: usize, code: &[u8]| {
            assert!(unsafe { crate::net::patch_code(page as usize + at, code) });
            page as usize + at
        };
        // mov eax, 1; add eax, ecx; ret
        let target = put(0, &[0xB8, 1, 0, 0, 0, 1, 0xC8, 0xC3]);
        let callers = [0x100, 0x200, 0x300].map(|at: usize| {
            // sub rsp, 40; call target; add rsp, 40; ret
            let mut code = *b"\x48\x83\xEC\x28\xE8....\x48\x83\xC4\x28\xC3";
            code[5..9].copy_from_slice(&(-(at as i32 + 9)).to_le_bytes());
            put(at, &code)
        });
        let bytes = || unsafe { *((page as usize + 0x100) as *const [u8; 0x300]) };
        let before = bytes();
        let calls = [callers[0] + 4, callers[1] + 4];
        unsafe { redirect_from(page as usize, &calls, 5, hook as *const () as usize, &OWN) };
        assert_eq!(bytes(), before);
        let [a, b, c, own] = [callers[0], callers[1], callers[2], target]
            .map(|f| unsafe { std::mem::transmute::<usize, Call>(f) }(4));
        assert_eq!([a, b, c, own], [50, 50, 5, 5]);
    }

    #[test]
    fn a_fiber_that_left_the_pool_stays_readable_for_a_while() {
        use windows_sys::Win32::System::Memory::*;
        const SIZE: usize = 0x40000;
        const APART: usize = 0x400;
        const LIST: usize = 0x20 / 8 + SIZE.ilog2() as usize;
        let groups = vec![0u64; 16 * APART / 8].leak();
        let pool = vec![3 * SIZE, groups.as_ptr() as usize].leak();
        let pool = pool.as_mut_ptr();
        let mut fibers = [0; 3];
        for i in 0..3 {
            // SAFETY: a stack of its own, laid out as the scheduler does it.
            unsafe {
                let how = MEM_RESERVE | MEM_COMMIT;
                let stack = VirtualAlloc(std::ptr::null(), SIZE, how, PAGE_READWRITE) as usize;
                fibers[i] = stack + SIZE - 0x80;
                let fiber = fibers[i] as *mut usize;
                *fiber = if i == 0 { 0 } else { fibers[i - 1] };
                *fiber.add(0x28 / 8) = stack;
                *fiber.add(0x70 / 8) = pool as usize;
            }
        }
        groups[LIST] = fibers[2] as u64;
        let _ = STM_LISTS.set([APART, 0x20]);
        STM_SIZES.store(SIZE, Release);
        STM_POOL.store(pool as usize, Release);
        let pages = |below: usize| {
            fibers.map(|fiber| unsafe {
                let mut page: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
                VirtualQuery((fiber - below) as _, &mut page, size_of_val(&page));
                (page.State, page.Protect)
            })
        };
        let there = || pages(0).map(|p| p == (MEM_COMMIT, PAGE_READWRITE));
        // SAFETY: the pool is this test's own and stays.
        let charged = || unsafe { *pool };
        for _ in 0..2 {
            trim_stacks();
            assert_eq!(groups[LIST] & STM_NODE, fibers[0] as u64);
            assert_eq!((there(), charged()), ([true; 3], 3 * SIZE));
            let [spare, a, b] = pages(INIT_COMMIT);
            assert_ne!(spare.1 & PAGE_GUARD, 0);
            assert_eq!([a.0, b.0], [MEM_RESERVE; 2]);
        }
        for (.., at) in LEFT.lock().unwrap().iter_mut() {
            *at = at.saturating_sub(LINK_READ);
        }
        trim_stacks();
        // Another test can already have the two addresses. Each took its charge along.
        assert_eq!((there()[0], charged()), (true, SIZE));
        STM_POOL.store(0, Release);
    }

    #[test]
    fn hid_gamepad_usage_matches_only_controllers() {
        for usage in [0x04, 0x05, 0x08] {
            assert!(is_hid_gamepad_usage(0x01, usage));
        }
        for (page, usage) in [(0x01, 0x02), (0x01, 0x06), (0x0C, 0x01), (0xFF00, 0x05)] {
            assert!(!is_hid_gamepad_usage(page, usage));
        }
    }

    #[test]
    fn hid_hotplug_registers_ignores_removals_and_unregisters() {
        assert!(register_hid_hotplug());
        assert_ne!(SDL_NOTIFY.load(Acquire), 0);
        SDL_DEFERRED.store(true, Release);
        assert_eq!(
            unsafe { on_hid_notify(0, std::ptr::null_mut(), 1, std::ptr::null(), 0) },
            0
        );
        assert!(SDL_DEFERRED.load(Acquire));
        exit_sdl();
        assert_eq!(SDL_NOTIFY.load(Acquire), 0);
        assert!(!SDL_DEFERRED.load(Acquire));
    }

    #[test]
    fn stop_present_resumes_edit_without_recreating_swapchain() {
        let mut skip = 1;
        assert_eq!(
            stop_present_action(false, false, &mut skip),
            StopPresent::NotClosing
        );
        assert_eq!(
            stop_present_action(true, false, &mut skip),
            StopPresent::DropFrame
        );
        assert_eq!(skip, 1);
        assert_eq!(
            stop_present_action(true, true, &mut skip),
            StopPresent::DropFrame
        );
        assert_eq!(skip, 0);
        assert_eq!(
            stop_present_action(true, true, &mut skip),
            StopPresent::ResumeEdit
        );
    }

    #[test]
    fn focus_transfers_the_request_with_the_new_viewports_input_fence() {
        let mut table = Vec::new();
        entry(&mut table, &Target::Viewport).request = Some(7);
        entry(&mut table, &Target::ServerViewport).input_seq = 2;
        let server = focus_viewport(&mut table, &Target::ServerViewport).unwrap();
        assert_eq!((server.request, server.wait_input), (Some(7), 2));
        assert_eq!(table[0].request, None);
    }

    #[test]
    fn active_viewport_switches_to_server_only_when_server_chain_ready() {
        assert_eq!(select_viewport_target(false, false), Target::Viewport);
        assert_eq!(select_viewport_target(false, true), Target::Viewport);
        assert_eq!(select_viewport_target(true, false), Target::Viewport);
        assert_eq!(select_viewport_target(true, true), Target::ServerViewport);
    }
}
