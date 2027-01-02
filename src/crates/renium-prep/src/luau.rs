//! Structural discovery of the host's Luau C API, for the bridge's native Luau driver.
//!
//! Luau registers its standard libraries from `luaL_Reg` arrays: `{const char*, lua_CFunction}`
//! pairs in initialized data, terminated by a null pair. Each array is found by the library
//! function names it holds, which are part of the Luau language and do not change between
//! releases. Each API function is then the n-th direct call of a library function whose
//! source is fixed by Luau, and every function reached by two derivations must agree. Nothing
//! here is keyed to a particular build.
use aho_corasick::AhoCorasick;
use anyhow::{Context, Result, bail, ensure};
use iced_x86::{
    Code, Decoder, DecoderOptions, FlowControl, Instruction, MemorySize, Mnemonic, OpKind, Register,
};
use pelite::image::{IMAGE_SCN_CNT_INITIALIZED_DATA, IMAGE_SCN_MEM_EXECUTE, IMAGE_SCN_MEM_WRITE};
use pelite::pe64::{Pe, PeFile};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::sync::OnceLock;

mod fixes;
mod kept;
mod known;
mod text;

const DATA_CHUNK: usize = 256 << 10;
const CODE_CHUNK: usize = 512 << 10;
/// What the bridge needs to drive Luau on a thread of the host's own VMs.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Luau {
    /// Offset of `lua_State::global`, read from `lua_newthread`.
    pub global_offset: u32,
    /// RVA of the function field of the `require` entry in the engine globals array.
    pub require_slot: u32,
    /// RVA of the engine `require` the slot holds in the unmodified image.
    pub require: u32,
    /// Function RVAs for the native driver.
    pub api: BTreeMap<String, u32>,
    /// The engine `loadstring` refuses a thread whose context flags carry the RobloxScript
    /// bit: the RVA of the context accessor it calls first, the flags byte and the bit.
    pub loadstring: u32,
    pub context: u32,
    pub context_flags: u32,
    pub context_bit: u32,
    /// The identity a thread runs with, and what comes with it, lie at
    /// `[[lua_State+identity[0]]+identity[1]]`, `identity[2]` bytes in all.
    pub identity: [u32; 3],
    /// Where the same data has the script a thread belongs to, a `std::weak_ptr`.
    #[serde(default)]
    pub thread_script: Option<u32>,
    /// In a running DataModel `loadstring` also requires a byte of the `ServerScriptService`
    /// instance (`LoadStringEnabled`): its offset.
    pub loadstring_gate: u32,
    /// A network client DataModel instead needs a dword of the DataModel to equal
    /// `client_allow`: its offset from the DataModel's instance pointer.
    pub client_gate: u32,
    pub client_allow: u32,
    /// Bit 0 of this byte of an instance locks its Parent.
    pub parent_lock: u32,
    /// Plugin manager offset, DataModel pointer offset, current-plugin lookup, exclusive flag,
    /// Deactivate and Instance name.
    #[serde(default)]
    pub plugin_mouse: Option<[u32; 6]>,
    #[serde(default)]
    pub own_work: Option<OwnWork>,
    /// Luau's page constructor and its position-independent prologue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_page: Option<(u32, u8)>,
    /// The 40 Luau block sizes followed by their reverse lookup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_classes: Option<u32>,
    /// Vftable slots of what a script calls to draw and no property tells of.
    #[serde(default)]
    pub draws: Vec<u32>,
    #[serde(default)]
    pub members: Option<Members>,
    /// None when its methods are not the ones the backend calls.
    #[serde(default)]
    pub language: Option<Language>,
    /// `Luau::compile` and its position-independent prologue length.
    #[serde(default)]
    pub compile: Option<(u32, u8)>,
    #[serde(default)]
    pub log: Option<Log>,
    /// Where the manager of the dialog of a loading place has its method for a plugin that is ready, and
    /// its method that asks for the end of the loading.
    #[serde(default)]
    pub cancel: Option<(u32, u32)>,
    /// Where a `PluginGui` has its id, a `std::string`.
    #[serde(default)]
    pub gui_id: Option<u32>,
    /// The DataModel's byte that says it has changes to save.
    pub unsaved: Option<u32>,
    /// Its setter, and where the two functions begin and end that change a place by themselves.
    #[serde(default)]
    pub unsaved_by: Option<[u32; 5]>,
    #[serde(default)]
    pub insertion_hash: Option<[u32; 2]>,
    #[serde(default)]
    pub serialize_place: Option<[u32; 2]>,
    /// AttributeChanged, its prologue, Studio's test for a saved instance, and the parent it visits.
    #[serde(default)]
    pub attributes: Option<[u32; 4]>,
    #[serde(default)]
    pub reparent: Option<[u32; 2]>,
    #[serde(default)]
    pub saver: Option<Saver>,
    #[serde(default)]
    pub server_test: Option<ServerTest>,
    #[serde(default)]
    pub place_text: Option<PlaceText>,
    #[serde(default)]
    pub due_threads: Option<DueThreads>,
    /// What Luau calls for a new thread and for one that goes, its prologue, and where a thread has its status.
    #[serde(default)]
    pub leaving: Option<[u32; 3]>,
    #[serde(default)]
    pub hang_monitor: Option<HangMonitor>,
    /// `SelectionColorController`'s step, which gives the renderer the colors of the settings.
    #[serde(default)]
    pub selection_colors: Option<u32>,
    #[serde(default)]
    pub fonts: Option<Fonts>,
    /// How each entry was derived, for audit.
    pub rules: Vec<String>,
}

/// How the engine loads the fonts that a DataModel's texts wait for, which it does only in its
/// pictures: `if new() && has(m) && missing(get(m)) { load(get(m)) }`. `m` is the pointer at `modules`
/// of the DataModel without its three lowest bits. `new` tells which of two font systems is on; the
/// other has no `missing`.
/// A layer of interface lays its labels out anew when a font has come, but `if drawn { ..;
/// mark(drawn) }`: `skip` is the jump over that, and `mark`, which writes one byte, has two free bytes
/// behind it.
/// `answer(request, DataModel, failed)` measures a text for a script and has that position-independent
/// prologue. It does `typesetter(get(m))->vftable[measure](&size, request->layout)`. `later(request,
/// failed)` has the DataModel call it in its next step. `flying` leads from what `get` gives to the
/// number of fonts that are on their way.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Fonts {
    pub modules: u32,
    pub new: u32,
    pub has: u32,
    pub get: u32,
    /// Older renderers call the loader every frame without a separate query.
    #[serde(default, skip_serializing_if = "is_none")]
    pub missing: u32,
    pub load: u32,
    pub skip: u32,
    pub mark: u32,
    pub answer: (u32, u8),
    pub layout: u32,
    pub typesetter: u32,
    pub measure: u32,
    pub later: u32,
    pub flying: (u32, u32),
    /// Where load reads a fallback file, the reader and the constructor of its shared bytes.
    pub file: Option<[u32; 3]>,
}

/// `save(saver, out, request, _)` writes a place into a file; the byte `busy` of the saver says that it does.
/// It has the place in a file's bytes from `bytes(saver, out, request, _)`, and before that once more, to
/// see whether anything changed since the last recovery copy, also where `kind` of the request, not 0,
/// says that it is none. Such bytes are a variant with a `std::string` as its second kind, and at `there`
/// whether it holds any.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Saver {
    pub recovery_queue: Option<(u32, u8)>,
    /// Where the recovery timer asks whether a local test is running.
    pub recovery_mode: Option<u32>,
    /// ZSTD_compress, its prologue and the range of the local file serializer.
    pub recovery_zstd: Option<[u32; 4]>,
    /// Zstd feature checks in the place compressor and the streaming compressor.
    #[serde(default)]
    pub zstd_cpu: Option<[[u32; 2]; 2]>,
    /// Studio's separate serializer for the test server's place.
    pub server_file: Option<[u32; 2]>,
    pub save: (u32, u8),
    pub busy: u32,
    pub bytes: (u32, u8),
    /// Called by `bytes` as `copy(job, out, place)` with the place locked. The request is `job[1]`.
    pub copy: Option<(u32, u8)>,
    /// `upload(serializer, place, url, _, _)` copies the place for Roblox, with it locked, and sends that.
    pub upload: Option<(u32, u8)>,
    pub gives_way: Option<GivesWay>,
    pub kind: u32,
    pub there: u32,
}

/// `refuse(format, ...)` throws Studio's own exception with that text, `failed()` tells Output of it, and
/// `forget(out + 8)` drops the error that `save` then leaves there, which it has if the byte at
/// `out + 0x38` is set. For a copy that isn't needed it leaves the number 1, a set byte at 4 and no error.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct GivesWay {
    pub refuse: u32,
    pub failed: (u32, u8),
    pub forget: u32,
}

/// Where Studio begins the test that `ExecuteMultiplayerTestAsync` asked for, `asked(service, request)`,
/// and where it ends such a call because the test did not start, `failed(service)`. Both are its answers
/// to messages, on the main thread. The action for a server saves the place for that first, and `save`
/// says whether it could: if not, Studio shows why, starts nothing and forgets to tell `failed`.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct ServerTest {
    pub asked: (u32, u8),
    pub failed: u32,
    pub save: (u32, u8),
}

/// How Studio saves a place as text. The call at `tree` is `tree(place, root, kind, shared, links, flags)`:
/// it adds to `root` an element for each object, property and value. The one at `write` is
/// `write(writer, root, shared, links)`. An object's element gets those of the objects in it last, by the
/// call at `children`, which is `children(object, element, filter, kind, shared, links, flags)`.
/// With `extra` the tree also takes a word after the flags and children takes a pointer there.
/// The writer has its stream at `stream` and is made of `open(writer, element, depth)`, `element(writer,
/// element, depth, null)`, `shared(writer, shared)`, `close(writer, element, depth)` and, with its
/// position-independent prologue, `char(stream, c)`. `drop(element, 1)` deletes one and all in it.
/// If `linked()`, elements wait in `links` until all are there.
/// `check(error, text, path, read)` writes the text to its file, reads that and compares both.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct PlaceText {
    #[serde(default)]
    pub extra: bool,
    pub root_copy: Option<u32>,
    pub tree: u32,
    pub write: u32,
    pub children: u32,
    pub stream: u32,
    pub open: u32,
    pub element: u32,
    pub shared: u32,
    pub close: u32,
    pub char: (u32, u8),
    pub drop: u32,
    pub linked: u32,
    pub check: (u32, u8),
}

/// In each step a part of `ScriptContext` resumes all threads that are due with the two functions `resume`,
/// each with the length of its prologue, however many there are. From the time at `deadline` on, on the
/// engine's clock, it ends every script that runs and lets the rest go, if the byte `limited` says that
/// there is such a time.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct DueThreads {
    pub resume: [(u32, u8); 2],
    pub deadline: u32,
    pub limited: u32,
}

/// Studio asks a person whether to stop a plugin or a command that runs too long. `added(monitor, place, ..)`
/// puts `asks(&(monitor, place), L, began, identity)` into a list of the place. `closed(object, flags)` deletes
/// the object with the monitor at `monitor`, for an edited place and for a test, and takes nothing out of
/// that list. Each has the length of its prologue.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct HangMonitor {
    pub added: (u32, u8),
    pub asks: (u32, u8),
    pub closed: (u32, u8),
    pub monitor: u32,
    /// What the place's next step runs after a question, and where that has the monitor.
    pub stepped: (u32, u8),
    pub slot: u32,
}

/// What a place does by itself while nobody touches it. `clock(&seconds)` is the time by which
/// `ScriptContext` keeps two heaps of sleeping threads, each a `std::vector` whose first entry
/// wakes first: the one of `task.wait` and `task.delay` at `tasks`, its wake time at `task_due` of
/// an entry; the one of `wait` and `delay` at `waits_in` of the object at `waits`, at `wait_due`.
/// `TweenService` steps the vector `tweens`, which those in `new_tweens` join. `TimerService`, which
/// `Debris` and others use, keeps a `std::map` at `timers`, its key, the wake time, at `timer_due`
/// of a node. What takes a timer away and what sets one are in `timer_changes`, each with the length of
/// its position-independent prologue: Studio's script analysis calls both on a thread of its own,
/// without a lock. `interrupt` is the callback in `lua_State::global` that Luau calls between
/// instructions. `ScriptContext` runs a place in three Luau states, one each for its scripts,
/// for plugins and for the engine's own scripts. The pointer to the first is at `states`, to the
/// next `stride` further, each as `hidden` says (see there).
/// `limits(&limits, L)` is what looks whether a script runs too long, and the length of its prologue.
/// The double at `since[1]` of `since[0](L)` is the time the thread went on. The byte at `deadline` of
/// `limits` says that all scripts have to end at the time in the double before it.
/// They lie at `context` of the `ScriptContext` and have the seconds of a script at `timeout`. A thread of
/// the context's own looks at them every 100 ms, for which it asks `began(context, &seconds)` when the
/// script that runs went on; `now(&seconds)` is that clock. While a place raises `Close` it hears of none.
/// `ask[0](&limits - ask[1], ask[2], 0)` has `limits` look at the next instruction, once.
/// Steps go by another clock, which a timer of a millisecond keeps: it reads the time only when
/// `ticks` is a multiple of a hundred, and guesses in between.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct OwnWork {
    pub clock: u32,
    pub ticks: u32,
    pub tasks: u32,
    pub task_due: u32,
    pub waits: u32,
    pub waits_in: u32,
    pub wait_due: u32,
    pub tweens: u32,
    pub new_tweens: u32,
    pub timers: u32,
    pub timer_due: u32,
    pub timer_changes: [(u32, u8); 2],
    pub interrupt: u32,
    pub states: u32,
    pub stride: u32,
    pub hidden: u32,
    pub limits: (u32, u8),
    pub since: [u32; 2],
    pub deadline: u32,
    pub context: u32,
    pub timeout: u32,
    pub began: (u32, u8),
    pub now: u32,
    pub ask: [u32; 3],
}

/// Studio's Properties widget lists `members(&vector, &instance)`, a
/// `std::vector<shared_ptr<IPropertyDescriptor>>`, and builds an item for each member
/// `visible(_, &member)` accepts and `items` has a factory for. It shows an item while no selected
/// instance hides its descriptor: `instance->vtable[hides](descriptor)`.
/// `free(pointer, bytes)` is the operator delete such a vector's buffer goes back to.
/// Slot `descriptor` of a `StandardPropertyDescriptor` member returns its
/// `Reflection::PropertyDescriptor`, whose name is the `std::string` behind the pointer at
/// `name`. `standard` and `attribute` are the RTTI type descriptors of the two member kinds.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Members {
    pub members: u32,
    pub visible: u32,
    pub free: u32,
    pub descriptor: u32,
    pub name: u32,
    pub standard: u32,
    pub attribute: u32,
    pub hides: u32,
    pub items: Items,
}

/// The widget's item factories: a member has one if its type (slot `slot`) carries either byte
/// `scalar`, is what one of `types` returns, or its id (at `id`) is a key of the first map of the
/// object at `maps`, or its descriptor a key of the second. `lists` are the maps' node lists.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Items {
    pub add_row: Option<u32>,
    pub maps: u32,
    pub lists: [u32; 2],
    pub slot: u32,
    pub id: u32,
    pub scalar: [u32; 2],
    pub types: [u32; 2],
}

/// What the bridge needs to gate the engine's frame loop and Edit-only patch preloading.
/// What the backend needs to read a part of the script tree once something looks there.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct PatchTree {
    /// Everything that looks at an instance's children for a script, or for the engine by name, with
    /// its prologue: one by its name, the list, all below into a list, one of a kind, one of a class,
    /// then what removes all, removes one, gives it another parent (its second argument), copies it,
    /// destroys it, asks for all below by a selector, for one below by its name and for the list of
    /// all below. The third, which makes that one, looks at its third argument, all others at the first.
    pub look: [[u32; 2]; 13],
    /// The calls that tell scripts of an instance that was added. Many signals share what they
    /// call, and `rbx` only listens in an engine that has that as Roblox made it.
    pub tells: [u32; 3],
    /// `(context, stream, parent, 0, 0, flags, 0, 0, 1, resource, 0)` reads a model into `parent`.
    pub read: u32,
    /// Its two calls that tell Roblox of a model with the hashes of its scripts, and the prologue
    /// of what they call. `rbx` uses this reader only while its code is as in the file.
    pub counts: [u32; 3],
    /// `(shared_ptr, 0)` marks all scripts from there on as Roblox's own.
    pub own: u32,
    /// Whether the running script may see an instance.
    pub may: u32,
    /// Where an instance has the `shared_ptr` to its children and its context, and what keeps
    /// scripts out: its own byte, its class and that class's bits, and which of them count.
    pub children: u32,
    pub context: u32,
    pub hidden: [u32; 3],
    pub hidden_bits: u64,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Render {
    /// RVA of the `int` caching the Qt event type the engine registers as "RenderViewUpdate".
    /// Delivering that event steps the edit session and renders its view.
    pub update_event_type: u32,
    /// RVA of the `DataModelPatchConfigurer` vtable slot that enables background patch
    /// preloading during Edit / post-Play (Play DataModels load on demand when disabled).
    #[serde(default)]
    pub patch_preload_slot: u32,
    /// Expected unmodified function RVA held by `patch_preload_slot`.
    #[serde(default)]
    pub patch_preload: u32,
    /// `DataModelPatchLoader::getCachedPatch`, its prologue, and where a `DataModelPatchConfigurer`
    /// has its loader and config.
    #[serde(default)]
    pub patch_read: [u32; 4],
    /// The calls in it that put down which patch was read, in a record that the loader has once.
    #[serde(default)]
    pub patch_notes: [u32; 5],
    /// What reads a chunk of a model file, and its prologue.
    #[serde(default)]
    pub patch_chunk: [u32; 2],
    /// Move and destructor slots for the std::string arm of SharedString's storage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch_text: Option<[u32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch_tree: Option<PatchTree>,
    /// Where a new `StudioTranslator` begins to read its table, that function's prologue, and the
    /// slot of `StudioTranslator::translate`.
    #[serde(default)]
    pub studio_text: [u32; 3],
    /// The slot of what reads a file for `AssetReader`, and what makes a `ReadOnlySharedBuffer` of
    /// bytes, their number and what frees them.
    #[serde(default)]
    pub content: [u32; 2],
    #[serde(default)]
    pub pools: Pools,
    #[serde(default)]
    pub unknown: Unknown,
    /// Server event subscription, notification, GUI replicators and watcher checks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gui_events: Vec<u32>,
    /// First and last opening calls to SetEnabled (equal when there is just one),
    /// its call that tells of a change with the length of that function's
    /// prologue, Clear, the recording signals in Edit, and what notes where parts are before a run.
    #[serde(default)]
    pub open_history: [u32; 10],
    /// What has the copies of `DataModelPatch.rbxm` that wait to be checked, and what checks them
    /// and from then on each at once: Studio's start page calls it when it can be used.
    #[serde(default)]
    pub patch_check: [u32; 2],
    /// What makes the DataModels of a test, `(tasks, out, request)`, where the request begins with
    /// whether a client is one of them; and its prologue.
    #[serde(default)]
    pub test_start: [u32; 2],
    /// What writes the edited place for a test, its prologue, and where in what it writes the camera
    /// lies: `(ask, DataModel)`, where `ask` is whether the camera belongs to it, then a pointer to a
    /// `std::string` with four ids of the place behind it.
    #[serde(default)]
    pub place_write: [u32; 3],
    /// To let the server read that while it is being written: the call in it for the text alone; what
    /// adds a chunk to the text, `(&text, &bytes, name, flags)`; what has a DataModel do something,
    /// `(&result, DataModel, work)`; the table of the work that writes the place; the reader's
    /// call for a file's header, `(&result, stream, header)`. With prologues, the last one that of
    /// what is called.
    #[serde(default)]
    pub place_stream: [u32; 8],
    /// Binary property columns for floats, unsigned, signed and 64-bit signed integers.
    #[serde(default)]
    pub place_numbers: [u32; 4],
    /// The slots of `RenderThrottleModel` that stop the picture, `push(kind)` and then `pop(kind)`.
    #[serde(default)]
    pub throttle: u32,
    /// The slot of `EngineContext` that ends it; those of `DataModelManager` that let the game end
    /// and that take the DataModel's lock; where a DataModel has its `StudioGameStateType`; then
    /// the task scheduler's `(arbiter, job)` that gives a job its turn, and the prologue of that.
    #[serde(default)]
    pub closing: [u32; 5],
    /// `wait(context)` until everybody who came into a DataModel to work there is out, and
    /// `take(arbiter)` and `give(arbiter)` for its lock.
    #[serde(default)]
    pub closing_wait: [u32; 3],
    /// The slot of `provide(replicator, old, new)`: a `ServerReplicator` comes to a DataModel or leaves it.
    /// Then that of `step(job, stats)`, which takes the players out of a server whose connections are lost,
    /// its `disconnect(replicator, reason)`, and where the job has its DataModel.
    #[serde(default)]
    pub replicator: [u32; 4],
    /// The slot of `step(job, stats)` of the job that writes what a game saves. In the job: its service, and
    /// the seconds since it looked. In the service: whether an end waits, for how many more seconds, and
    /// whom it then calls.
    #[serde(default)]
    pub saves: [u32; 6],
    /// ClosePlace after the save decision, its prologue, and the key and getter for task-local data.
    #[serde(default)]
    pub close_place: [u32; 4],
    /// What makes the queue of the plugin settings to write, `(store, queue, its name, room)`, and
    /// its prologue, or its single call and the length of that call.
    #[serde(default)]
    pub settings_queue: [u32; 2],
    /// What takes the version of a package as it comes, `(request, answer)`, its prologue,
    /// `reason(answer, &out)` that says why one did not, and the methods of the callback that
    /// `SetPackageVersion` hands to it.
    #[serde(default)]
    pub package_version: [u32; 4],
    /// What starts Roblox's own interface scripts in a DataModel, `(context)`, and its prologue.
    #[serde(default)]
    pub interface: [u32; 2],
    /// What makes a fiber one of the engine's tasks, with its name; the pointer to what runs
    /// fibers; and the functions that wrap a closure, start a fiber with it and let go of that.
    #[serde(default)]
    pub task: [u32; 5],
    /// The slot of `RemoteDebuggerServer` that brings it its DataModel, `(debugger, old, new)`, and
    /// what it calls without a new one: it lets go of Studio's part of the debugger.
    #[serde(default)]
    pub debugger_end: [u32; 2],
    /// The same for Studio's part, a `DebuggerConnection`: the function, and the prologue of that.
    #[serde(default)]
    pub debugger_heard: [u32; 2],
    /// Connects two debugger signals, its prologue, the vector of subscriptions and how to free
    /// a slot on its last weak reference.
    #[serde(default)]
    pub debugger_signals: [u32; 4],
    /// Five debugger listeners and their prologues, then Resume, ScriptContext
    /// from a Luau thread and lua_getinfo for the stopped frame.
    #[serde(default)]
    pub debugger_pause: ([[u32; 2]; 5], [u32; 3]),
    /// AppBridge subscribes to VRService on each change of DataModel, then drops the connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vr_listener: Option<u32>,
    /// With the subscription inlined, its service lookup and slot insertion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vr_inline: Option<[u32; 2]>,
    /// What hears in the debugger that a connection ends and keeps it in a list, `(it, connection)`,
    /// its prologue and where the list is: what has the breakpoints, a map in it; what shows them, a
    /// pointer to a map; and what follows copies of scripts, a tree. The last two are weak pointers.
    #[serde(default)]
    pub ended: [[u32; 3]; 3],
    /// `erase(map, connection)` of the maps, `extract(tree, node)` and `destroy(tree, tree, node)`.
    #[serde(default)]
    pub ended_erase: u32,
    #[serde(default)]
    pub ended_tree: [u32; 2],
    /// `(streams)`: one of the two sides of the debugger's streams, made when it is asked for first,
    /// its prologue and where the streams have it. They have a weak pointer to themselves at 8.
    #[serde(default)]
    pub sides: [[u32; 3]; 2],
    /// The slot by which the debugger's streams close, `(stream, what)`, and what that calls first, which
    /// needs no peer.
    #[serde(default)]
    pub stream_close: [u32; 2],
    /// The slot by which `ContextActionService` hears of its DataModel, and its `UnbindAllActions`.
    #[serde(default)]
    pub actions_end: [u32; 2],
    /// Action bindings in the service, their core vector, how to copy a name and unbind it.
    #[serde(default)]
    pub core_actions: [u32; 4],
    /// The slot by which `SurfaceGui`, `AdGui` and `UIDragDetector` hear that they were moved, and where
    /// they have a shared pointer to what they are shown on or dragged in. Then where a drag detector has its
    /// state, and where that has shared pointers, from what counts it.
    #[serde(default)]
    pub pins: Vec<Vec<u32>>,
    /// StudioPluginRibbonActionHost's slot for a new DataModel and its method for a retired ID.
    #[serde(default)]
    pub ribbon_models: [u32; 2],
    /// The ribbon setter selects the per-ID map when this byte is set.
    #[serde(default)]
    pub ribbon_by_id: u32,
    /// PluginToolbarButtonRelay's map insertion, its prologue, rehash and string move assignment.
    #[serde(default)]
    pub button_states: [u32; 4],
    /// PluginActionRelay's state insertion, its prologue and rehash.
    #[serde(default)]
    pub action_states: [u32; 3],
    /// MemStorage lookup, guard try_lock and unlock, and erase by signal name.
    #[serde(default)]
    pub mem_signals: [u32; 4],
    /// MemStorage value lookup and erase by response header name.
    #[serde(default)]
    pub mem_headers: [u32; 2],
    /// The two intern pools and their rehash functions by string, value and ID.
    #[serde(default)]
    pub intern_tables: [u32; 5],
    /// GetProductInfo's task call and the matching promise's setValue.
    #[serde(default)]
    pub product_answer: [u32; 2],
    /// TexturePackGenerator's first map lookup for a model and erase by model.
    #[serde(default)]
    pub texture_packs: [u32; 2],
    /// Constructions of both replies to a texture pack and a property set upload.
    #[serde(default)]
    pub pack_replies: [u32; 4],
    /// Where a picture that failed is queued again, the stack slots of the time it waits for and of
    /// whether it asks for the original, and the picture's number. Then the call that sorts Roblox's
    /// answers and that number in what RSI has there.
    #[serde(default)]
    pub picture_retry: [u32; 6],
    /// Deleting destructor, timer field and the engine's own timer cancellation.
    #[serde(default)]
    pub expired_timer: [u32; 3],
    /// Arena JSON writers' deleting destructors and the allocator's delete.
    #[serde(default)]
    pub arena_writers: [u32; 3],
    /// LocalStorage's call to construct its JSON output and writer.
    #[serde(default)]
    pub storage_writer: u32,
    /// Append a DataModelTask and its prologue, or the manager's slot, vector field
    /// and argument destructor when the append is inlined.
    #[serde(default)]
    pub add_task: Vec<u32>,
    /// `(it, message)`: an object was taken out of its parent, its prologue, and
    /// `forget(records, weak object)`.
    #[serde(default)]
    pub removed: [u32; 3],
    /// Where the handler of an added child looks for its parent's record, and where a record
    /// says that somebody has asked for the children.
    #[serde(default)]
    pub child_added: [u32; 2],
    /// What starts the test that a plugin asks for, `(controller, request)`, its prologue, where the
    /// controller has the test while there is one, where the request has the kind of it, and where a
    /// `RunService` has its state.
    #[serde(default)]
    pub test_ask: [u32; 5],
    /// What moves a validated StudioTestService request into its outgoing message, and its prologue.
    #[serde(default)]
    pub test_post: [u32; 2],
    /// The slot of such a test, a `PlayTestExecutor`, that hears that Studio is back in Edit, and where
    /// the test has that its start failed.
    #[serde(default)]
    pub test_over: [u32; 2],
    /// The slot of the deleting destructor of a test with a server, a `ServerAndClientsTestExecutor`,
    /// those of what takes the server's question for the test's arguments and its result, and that of what
    /// ends the controller's test once Studio has none of a test's processes left.
    #[serde(default)]
    pub test_messages: [u32; 4],
    /// The slots of the deleting destructor and the step of a world's `InstanceObjectManager`, and what
    /// notes a model in each of its two lists for that step, with its prologue.
    #[serde(default)]
    pub noted_models: [u32; 5],
    /// What closes a script editor's document and makes the next one, and its prologue.
    #[serde(default)]
    pub new_document: [u32; 2],
    /// What ends the copy of the place that a test runs, and its prologue; and the last part of a
    /// start's `StudioTeleports-PlaySoloStart`, and the prologue of that; and the slot of the last part of
    /// all of a start.
    #[serde(default)]
    pub test_stop: [u32; 5],
    /// What takes a test to the place that its player goes to, and what tells the game that they stay,
    /// each with its prologue.
    #[serde(default)]
    pub test_moves: [u32; 4],
    /// RVA of `STM`'s fiber-stack allocator (`VirtualAlloc` + `VirtualProtect(PAGE_GUARD)`).
    #[serde(default)]
    pub stm_stack_alloc: u32,
    /// Byte length (>= 14) of position-independent prologue instructions at `stm_stack_alloc`.
    #[serde(default)]
    pub stm_stack_prologue: u8,
    /// The fibers' pool keeps unused stacks in 16 groups of lists: how far apart the groups are and
    /// where the lists begin in one.
    #[serde(default)]
    pub stm_stack_lists: [u32; 2],
    /// RVA of what takes from these lists, and the length of its prologue as above.
    #[serde(default)]
    pub stm_take: [u32; 2],
    /// RVA of `SDL_Init` (5-byte tail jump to `SDL_InitSubSystem` plus `int3` padding).
    #[serde(default)]
    pub sdl_init: u32,
    /// RVA of `SDL_InitSubSystem`.
    #[serde(default)]
    pub sdl_init_sub: u32,
    /// `PluginToolbarButtonRelay` switches a ribbon button that belongs to a plugin: RVA of the
    /// vtable slot called for each DataModel that comes to the front, and the vtable offset of
    /// its `QAction`.
    #[serde(default)]
    pub plugin_button: [u32; 2],
    /// RVAs of the vtable slots of `step(job, stats)` of the jobs that raise `Heartbeat` and
    /// `PreRender`. The seconds since the job's last step are the second `f64` of `stats`.
    #[serde(default)]
    pub job_steps: [u32; 3],
    /// The same slot of PhysicsJob and the offset of its DataModel.
    #[serde(default)]
    pub physics_job: [u32; 2],
    /// See `world_step`.
    #[serde(default)]
    pub world_step: [u32; 2],
    /// RVA and prologue of `raise(dm, seconds: f32)`, which raises `PreRender` and the like, and of
    /// `input(UserInputService, seconds: f32)`, which it calls before; and where `HeartbeatTask` has
    /// its DataModel.
    #[serde(default)]
    pub beat: [u32; 5],
    /// All zero when the release does not match: the profiler then writes labels as in Studio.
    #[serde(default)]
    pub profiler: Profiler,
    /// Where the selector dispatches the remaining parts after a pseudo element.
    #[serde(default)]
    pub style_parts: u32,
    /// The places of the backend's `fixed.rs`, by their numbers there, as far as they are here.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fixed: BTreeMap<u32, known::Place>,
    /// What gives a text an empty row, how high that is, and the call that can leave a cut text without rows.
    #[serde(default)]
    pub cut_rows: [u32; 3],
    /// Releasing a SharedTable and reading a selector inside another.
    #[serde(default)]
    pub nesting: [[u32; 2]; 2],
    /// The two UI drag movers and the methods that can drop one during a move.
    #[serde(default)]
    pub drag_changes: [[u32; 2]; 4],
    /// Comparison of a path cost against zero, before substituting the default cost.
    #[serde(default)]
    pub path_cost: u32,
    /// The repeated part of a scripted physics step and its prologue size.
    #[serde(default)]
    pub scripted_step: [u32; 2],
    /// Table of Studio's stream over bytes supplied to the model reader.
    #[serde(default)]
    pub given_bytes: u32,
    /// SweepPartAsync job, prologue size and the callback that returns a geometry error.
    #[serde(default)]
    pub sweep_part: [u32; 3],
    /// The pose of a joint, its prologue size, and the two reads of an attachment's part.
    #[serde(default)]
    pub joint_pose: [u32; 4],
    /// Branch round the component bounds check when separating a union.
    #[serde(default)]
    pub component_check: u32,
    /// Mesh grid builder and its prologue size for precise collision shapes.
    #[serde(default)]
    pub collision_shape: [u32; 2],
    /// ResetWaypoints, its prologue, four calls that play a step and the three notifications afterwards.
    #[serde(default)]
    pub history_steps: [u32; 9],
    /// Outer layout and the two page notifications.
    #[serde(default)]
    pub layout_checks: [[u32; 2]; 3],
    #[serde(default)]
    pub layout_parent: [u32; 2],
    /// Decoded sound publication and release calls, sample table, pool owner and free tag.
    #[serde(default)]
    pub samples: [u32; 7],
    /// Vorbis codebook cleanup, initialization, and map type one value count.
    #[serde(default)]
    pub vorbis: [u32; 7],
    /// Owner and ancestor calls, class getters and layout methods for GuiBase2d.
    #[serde(default)]
    pub layout_owner: [u32; 8],
    /// Parent lookup slot, node and local layout when these move.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_fields: Option<[u32; 3]>,
    /// The two replicator walks, their accessor and step, the replication flag and the static data range.
    #[serde(default)]
    pub reference_properties: [u32; 7],
    /// Two RTTI calls, the primary tables they can recognize, and each IAdornable offset.
    #[serde(default)]
    pub instance_casts: ([u32; 9], [u32; 7]),
    /// The direction and font splitters during TextScaled layout.
    #[serde(default)]
    pub fit_runs: [u32; 2],
    /// The two font releases, PreRender UI update and HarfBuzz shaping call.
    #[serde(default)]
    pub shaping: [u32; 4],
    /// Where the cost estimate and the request choose a texture level.
    #[serde(default)]
    pub mip_levels: [u32; 2],
    /// The call for the first snapshot's worker count.
    #[serde(default)]
    pub join_tasks: u32,
    /// Studio's ready empty shared string and where one counts its owners. Then what makes one of
    /// a text without and with a kind of hash, each with the length of its first instructions.
    #[serde(default)]
    pub shared_strings: [u32; 6],
    /// Both constructors of the terrain packet queue.
    #[serde(default)]
    pub terrain_queue: [u32; 2],
    /// Where the client decodes a chunk only to measure it.
    #[serde(default)]
    pub terrain_length: u32,
    /// The allocation tag before the row table check.
    #[serde(default)]
    pub terrain_grid: u32,
    /// The row lookup in the terrain encoder.
    #[serde(default)]
    pub terrain_write: u32,
    /// Records a script's flag name in the process-wide counts, and its prologue length.
    #[serde(default)]
    pub count_flag: [u32; 2],
    /// Functions whose allocations outlive a test and that take no lock: what makes an event of
    /// the log of loading's milestones, what copies a record of a session's log, what fills the
    /// two tables of each peer with numbers and with texts, what copies the record of a request,
    /// and what finds or adds an entry of the renderer's debug drawing. Each with its
    /// prologue length. Zero where the release differs.
    #[serde(default)]
    pub kept: [[u32; 2]; 6],
    /// Calls whose allocations outlive a test too, in functions that take locks: `new` of an
    /// engine context, the one that makes room in the table of its modules, `new` of an entry of
    /// the log of milestones, the copy of a line into `LogService`'s history, and the four texts
    /// that a line takes over from another.
    #[serde(default)]
    pub kept_calls: [u32; 8],
    /// Convex hull computation and its prologue, then three calls passing
    /// mesh points and another five when Studio has a second hull builder.
    #[serde(default)]
    pub hulls: Vec<u32>,
    /// Packing and freeing points, building and releasing a cached shape.
    #[serde(default)]
    pub shared_hulls: [u32; 4],
    /// Calls that validate a parent change, announce removals (move and destroy), additions and
    /// removal signals, then Studio's function for reporting a refused change.
    #[serde(default)]
    pub move_calls: [u32; 6],
    /// ScriptContext's queue offset, four event calls, the workspace test, both ways to enqueue,
    /// the thread's current operation and the wait callback's run, copy and drop functions.
    #[serde(default)]
    pub event_calls: [u32; 12],
    /// Camera interpolation, profiler request, block cast, region query, audio cancellation and
    /// layout sorting. Each function with its prologue size, or zero when it no longer matches.
    #[serde(default)]
    pub checked_methods: [[u32; 2]; 6],
    /// Counting terrain cells, asking for a path twice, decoding marker names, and the sort getter.
    #[serde(default)]
    pub checked_calls: [u32; 5],
    /// Sending a property change, the signal's vtable and handler, the parallel queue, its
    /// extension and the allocator for the object that a queued call holds.
    #[serde(default)]
    pub property_calls: [u32; 6],
    /// Sending ChildAdded to the same listeners, from the change of Parent.
    #[serde(default)]
    pub child_signal: u32,
    /// Testing a part and a pair, each with its prologue size, then the pair filter and the
    /// test against the terrain.
    #[serde(default)]
    pub terrain_contacts: [u32; 6],
    /// A StyleLink's ancestry change, its prologue size and the Instance handler it ends with.
    #[serde(default)]
    pub style_link: [u32; 3],
    /// Following a drag, its prologue size and the last query before the detector uses its
    /// mover. One each for DragDetector and UIDragDetector.
    #[serde(default)]
    pub drag_detectors: [[u32; 3]; 2],
    /// Where a UIDragDetector asks for the turn of its ReferenceUIInstance without looking if it has one.
    #[serde(default)]
    pub drag_turn: u32,
    /// An AnimationTrack entering the place, its prologue size, and Studio's error output.
    #[serde(default)]
    pub animation_track: [u32; 3],
    /// The FMOD channel method that multiplies a voice's frequency by its Doppler factor.
    #[serde(default)]
    pub voice_speed: u32,
    /// Methods that may see a service, place, script or setting change while they run.
    #[serde(default)]
    pub object_checks: [[u32; 2]; 6],
    #[serde(default)]
    pub humanoid_workspace: u32,
    /// Change of place, two calls that renew a picture, terrain's image list, and the functions
    /// for resuming the materials and images still loading when a test ends.
    #[serde(default)]
    pub materials: [u32; 17],
    /// The part of a material pack after its name can move as a unit.
    #[serde(default, skip_serializing_if = "is_none")]
    pub pack_shift: u32,
    /// Building the list of bodies for StepPhysics, both steps and the notifier slot.
    #[serde(default)]
    pub physics_steps: [u32; 7],
    /// Measuring a table row and its fallback when it leaves the table.
    #[serde(default)]
    pub table_row: [u32; 3],
    /// Uploads beside a file save, the union key, wait and cleanup calls and key helpers.
    #[serde(default)]
    pub union_uploads: [u32; 8],
    /// Allocations of an HTTP redirect cache entry, its key and its destination.
    #[serde(default)]
    pub redirect_cache: [u32; 3],
    /// Allocation of the physics primitive in the BasePart constructor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primitive_alloc: Option<u32>,
    /// The calls by which the touch service reads the clock, to tell a tap, a long press and a
    /// swipe apart.
    #[serde(default)]
    pub touch_clock: [u32; 7],
    /// The call that ends what reports counters to Roblox, and the flag for how long that waits.
    #[serde(default)]
    pub start_counters: [u32; 2],
    /// Where the function that takes Roblox's answer to them begins and ends.
    #[serde(default)]
    pub counters_answered: [u32; 2],
    /// Two calls constructing HTTP requests and two setting their shared User-Agent.
    #[serde(default)]
    pub user_agent: [u32; 4],
    /// The conversion of an old collision shape and its prologue, the walk that converts a place's
    /// and its prologue, what goes through the meshes below an instance, where a mesh keeps its
    /// shape, its bytes, what they say about themselves, whether the mesh has a weight, and where
    /// in the mesh the shape is.
    #[serde(default)]
    pub shapes: [u32; 10],
    /// `apply(manager, theme, bool, bool)` of Studio's theme manager and the bytes of its
    /// position-independent prologue.
    #[serde(default)]
    pub theme: [u32; 2],
    /// `known(enum, text, &value)`, a stub, that a joining player's texts for the place's owner
    /// and chat go through. It leaves `value` alone when the enum has no such text.
    #[serde(default)]
    pub join_enum: u32,
    /// `look(keyboard, held, _)`, which tells the engine's own cameras which of the keys that move them
    /// are held, and the bytes of its position-independent start.
    #[serde(default)]
    pub camera_keys: [u32; 2],
    /// Paints the border around the 3D view of a place, in the colors of the theme.
    #[serde(default)]
    pub view_border: u32,
    /// Turns a fetched mouse icon into a Qt cursor for the native viewport.
    #[serde(default)]
    pub view_cursor: u32,
    /// The branch that leaves Studio's Diagnostics tree empty when there is no Stats service.
    #[serde(default)]
    pub diagnostics_view: u32,
    /// The displacement of the branch for a missing Lighting result and the distance to the return.
    #[serde(default)]
    pub lighting_result: [u32; 2],
    /// `push(list, L)`, which gives a script the arguments of a call, and the bytes of its
    /// position-independent start.
    #[serde(default)]
    pub push_arguments: [u32; 2],
    /// `run(job)`, which works through the tasks of a place, and the bytes of its
    /// position-independent start.
    #[serde(default)]
    pub place_tasks: [u32; 2],
    /// The slot by which `PatchBundlerFileWatch` hears of its DataModel, and where it has that it
    /// watches.
    #[serde(default)]
    pub file_watch: [u32; 2],
    /// What `IncrementalPatchBuilder` builds with, its prologue, and where that has whether it was
    /// started.
    pub patch_build: [u32; 3],
    /// `end(move)` of `WorldRoot:IKMoveTo`, the bytes of its position-independent start, and where the
    /// move has its list of parts.
    #[serde(default)]
    pub move_end: [u32; 3],
    #[serde(default)]
    pub settings: Settings,
    #[serde(default)]
    pub headless: Headless,
    /// How each entry was derived, for audit.
    pub rules: Vec<String>,
}

/// The short jump to wait for the account and the call that signals an answer, both in Studio.
/// The user has number `id(user)`. A test takes the settings from `age` to just before `known`
/// with `copy(user, to)`, whose position-independent start has `copy_prologue` bytes.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub pending: u32,
    pub answered: u32,
    pub id: u32,
    pub age: u32,
    pub known: u32,
    pub copy: u32,
    pub copy_prologue: u8,
}

/// The pools of a fixed size that all of the engine shares: where the pointer to one is, the guard of
/// that static, and its size. And the jump past the pool of colliding pairs in what a DataModel has for
/// collisions, which it takes when it is told to do without one. For the pool of sound's buffers the
/// calls that make and end it, and its size.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Pools {
    pub shared: Vec<[u32; 3]>,
    pub collision: u32,
    /// The branch to the backing allocator when an AtomicPoolArena is full.
    #[serde(default)]
    pub atomic: u32,
    pub sound: [u32; 3],
    /// Sizes and cache names in the image, and their replacements in headless.
    #[serde(default)]
    pub room: Vec<[u32; 2]>,
    /// Two branches to make a bitstream on demand, then the one past the pair made in advance.
    #[serde(default)]
    pub bitstreams: [u32; 3],
    /// The call that makes the owner of the text of Studio's settings, where that has the
    /// `shared_ptr` to it, and the vftable of the text.
    #[serde(default)]
    pub settings: [u32; 3],
    /// How many entries the table of colliding pairs gets at most when it is full.
    #[serde(default)]
    pub pairs: u32,
}

/// The settings that Studio doesn't know: the call that sets any, with the lock held; the search for a
/// name in such a map, and the one function that searches the settings without the lock, each with
/// the length of its position-independent prologue; and what takes the lock, what gives it back
/// and where the settings have it.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Unknown {
    pub set: u32,
    /// Where the setter adds the name to the map, already under its lock.
    #[serde(default)]
    pub entry: u32,
    pub search: [u32; 2],
    pub read: [u32; 2],
    pub lock: [u32; 3],
}

/// `label(kind, value, data, bytes, text, id)` of the engine's profiler and its position-independent
/// prologue length. `*state` has the mask of the groups that are on at `groups`.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Profiler {
    pub label: u32,
    pub label_prologue: u8,
    pub state: u32,
    pub groups: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle: Option<[u32; 7]>,
}

/// What the bridge needs to keep the saved sign-in when the internet fails during the login,
/// and to sign in through the shell's login page. `LoginController` members:
/// - authorize_url: `std::string (this)`, the page Studio's embedded and external login open.
/// - receive_code: `void (this, string_view url, bool addAccount)`, the embedded login's answer.
/// - await_browser: `void (this)`, listen for the answer the user's browser hands to Studio.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Auth {
    /// `ILoginController::login`: its vtable slot and what the slot holds.
    pub login_slot: u32,
    pub login_fn: u32,
    /// The callback of a login's failed token request, and where its captures hold the reason.
    pub reauth_slot: u32,
    pub reauth_fn: u32,
    pub reason: u32,
    /// Where the code holds the time limit of a token request in ms.
    pub token_limit: u32,
    /// Deletes the saved sign-in and revokes it at Roblox.
    pub forget_fn: u32,
    /// `void (?, ?, std::string* why)`: the start failed. Studio says so in a window of its own.
    pub give_up_fn: u32,
    pub authorize_url: u32,
    pub receive_code: u32,
    pub await_browser: u32,
    pub rules: Vec<String>,
}

/// What the bridge needs to block cloud uploads and publishes under `RENIUM_ISOLATE_DIR`.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Net {
    #[serde(default)]
    pub curl_setopt: u32,
    #[serde(default)]
    pub upload_src: u32,
    #[serde(default)]
    pub upload_dst: u32,
    /// The call in which the web thread waits, for 1 ms at the most while a request is open.
    #[serde(default)]
    pub web_wait: u32,
    /// Where Studio calls `curl_multi_info_read` for what has finished, and `curl_multi_remove_handle`
    /// to give a request up.
    #[serde(default)]
    pub web_done: Vec<u32>,
    #[serde(default)]
    pub web_cancel: u32,
    /// Where it calls `curl_multi_add_handle` for a new one.
    #[serde(default)]
    pub web_add: u32,
    /// `curl_easy_getinfo` and `curl_multi_setopt`.
    #[serde(default)]
    pub web_info: u32,
    #[serde(default)]
    pub web_set: u32,
    /// curl's table of functions for HTTP/2.
    #[serde(default)]
    pub web_h2: u32,
    /// Where Studio waits for the sources of a place's linked scripts, where it asks whether one may be
    /// loaded and where a script gets its own, and the place in a script's vtable of the function that says
    /// where that lies.
    #[serde(default)]
    pub linked_waits: Vec<u32>,
    #[serde(default)]
    pub linked_may: u32,
    #[serde(default)]
    pub linked_put: u32,
    #[serde(default)]
    pub linked_slot: u32,
    #[serde(default)]
    pub rules: Vec<String>,
}

/// Studio's Properties widget (see `Members`). `cast` are the functions testing
/// `dynamic_cast<StandardPropertyDescriptor>`, `control` those loading the vftable of
/// `_Ref_count<AttributePropertyDescriptor>`, the attribute member factory.
/// - visible: the one cast test whose first call is a cast test ending in a virtual tail call.
/// - descriptor: the slot of the first virtual call after its cast. Its next direct call gets
///   the member's ReflectionMetadata: after the same virtual call it passes the descriptor (rdx)
///   to a lookup that tail-calls a find with the descriptor's name pointer, read at `name`.
/// - members: the one caller of the factory making more than four calls; free: what it calls after
///   the last check whether a buffer has 4096 bytes or more, the delete of its vector's.
/// - hides: the vtable slot of the one cast test that calls a loaded method and tests its answer
///   at once, the filter's question to each selected instance.
/// - items: the last tested call of visible's one caller, on `maps`; the last tested call of
///   that is the lookup itself.
fn members(image: &Image, rules: &mut Vec<String>) -> Result<Members> {
    // RTTI type descriptors sit 16 bytes before their names.
    let standard = image.text(".?AVStandardPropertyDescriptor@Descriptors@RBX@@")? - 16;
    let attribute = image.text(".?AVAttributePropertyDescriptor@Descriptors@RBX@@")? - 16;
    let count = ".?AV?$_Ref_count@VAttributePropertyDescriptor@Descriptors@RBX@@@std@@";
    let (cast, control) = (
        image.users_of(standard)?,
        image.users_of(image.class(count)?)?,
    );
    let pos = |code: &[Instruction], what: &str, f: &dyn Fn(&Instruction) -> bool| {
        code.iter()
            .position(f)
            .with_context(|| format!("no {what}"))
    };
    let is = |i: &Instruction, m, r| i.mnemonic() == m && i.op0_register() == r;
    let call = |i: &Instruction| {
        is(i, Mnemonic::Call, Register::None) && i.op0_kind() == OpKind::NearBranch64
    };
    let virt = |i: &Instruction, m| {
        i.mnemonic() == m
            && i.op0_kind() == OpKind::Memory
            && i.memory_base() != Register::RIP
            && i.memory_index() == Register::None
    };
    let to = |code: &[Instruction], what| {
        Ok::<_, anyhow::Error>(code[pos(code, what, &call)?].near_branch_target() as u32)
    };
    let one = |found: Vec<u32>, what: &str| {
        ensure!(
            found.len() == 1,
            "{} candidates for {what}: {found:x?}",
            found.len()
        );
        Ok(found[0])
    };
    let tail = |f: &u32| {
        image
            .whole(*f)
            .is_ok_and(|c| c.iter().any(|i| virt(i, Mnemonic::Jmp)))
    };
    let tails: Vec<u32> = cast.iter().copied().filter(tail).collect();
    let first = |f: &u32| {
        image
            .calls(*f)
            .is_ok_and(|c| c.first().is_some_and(|c| tails.contains(c)))
    };
    let mut visible: Vec<_> = cast.iter().copied().filter(first).collect();
    if visible.is_empty() {
        let value = image.value("/luau/members/visible")?;
        if cast.contains(&value) {
            visible.push(value);
        }
    }
    let visible = one(visible, "the member rule")?;
    let code = image.whole(visible)?;
    let code = &code[pos(&code, "cast", &|i| {
        is(i, Mnemonic::Lea, Register::R9) && i.ip_rel_memory_address() == u64::from(standard)
    })?..];
    let code = &code[pos(code, "cast call", &call)? + 1..];
    let descriptor =
        code[pos(code, "descriptor", &|i| virt(i, Mnemonic::Call))?].memory_displacement64();
    let code = image.whole(to(code, "metadata getter")?)?;
    let code = &code[pos(&code, "descriptor call", &|i| {
        virt(i, Mnemonic::Call) && i.memory_displacement64() == descriptor
    })?..];
    let code = &code[pos(code, "descriptor argument", &|i| {
        is(i, Mnemonic::Mov, Register::RDX)
    })?..];
    let lookup = to(code, "metadata lookup")?;
    // The lookup's unwind entries split it in parts; it runs to its padding.
    let bytes = image.pe.derva_slice::<u8>(lookup, 0x400)?;
    let code: Vec<Instruction> = (Decoder::with_ip(64, bytes, lookup.into(), DecoderOptions::NONE)
        .iter())
    .take_while(|i| i.mnemonic() != Mnemonic::Int3)
    .collect();
    let out =
        |i: &Instruction| !(lookup..lookup + 0x400).contains(&(i.near_branch_target() as u32));
    let jump = pos(&code, "tail call", &|i| {
        is(i, Mnemonic::Jmp, Register::None) && out(i)
    })?;
    let name = (code[..jump].iter().rev())
        .find(|i| is(i, Mnemonic::Mov, Register::RDX) && i.op1_kind() == OpKind::Memory)
        .context("no name argument")?
        .memory_displacement64() as u32;
    let factory = one(control, "the attribute member factory")?;
    let many = |f: &u32| image.calls(*f).is_ok_and(|c| c.len() > 4);
    let members = one(
        image.callers(factory)?.into_iter().filter(many).collect(),
        "the member list",
    )?;
    let code = image.whole(members)?;
    let freed = |code: &[Instruction]| {
        let size = code.iter().rposition(|i| {
            is(i, Mnemonic::Cmp, Register::RDX)
                && i.code() == Code::Cmp_rm64_imm32
                && i.immediate32to64() == 0x1000
        })?;
        to(&code[size..], "delete").ok()
    };
    // The vector destructor may have been outlined into its own function.
    let free = freed(&code)
        .or_else(|| {
            let free = image.value("/luau/members/free").ok()?;
            image
                .calls(members)
                .ok()?
                .into_iter()
                .find_map(|f| (freed(&image.whole(f).ok()?) == Some(free)).then_some(free))
        })
        .context("no freed vector")?;
    let descriptor = descriptor as u32;
    let hides = one(
        (cast.iter())
            .filter_map(|&f| hide_slot(&image.whole(f).ok()?))
            .collect(),
        "the instance rule",
    )?;
    let items = items(image, one(image.callers(visible)?, "the item lookup")?)?;
    rules.push(format!(
        "members.hides = the slot a cast test calls through a register and tests -> {hides:#x}; items = the lookup under the caller of members.visible -> {items:x?}"
    ));
    rules.push(format!(
        "members.visible = the cast test whose first call is a cast test with a virtual tail call -> {visible:#x}, descriptor slot {descriptor:#x}, name at {name:#x} of lookup {lookup:#x}; members = the caller of factory {factory:#x} with over four calls -> {members:#x}, free = its last delete of a vector -> {free:#x}"
    ));
    Ok(Members {
        members,
        visible,
        free,
        descriptor,
        name,
        standard,
        attribute,
        hides,
        items,
    })
}

/// Two functions `(listener, message)` of a `LogService`, each with its detour length, called at once
/// in the thread that prints: one for a line of text, one for values. The scripts of the DataModel
/// hear of it in its next step. The listener holds the service at `service`. Those of all DataModels
/// get every message: the number of its DataModel is at `from` of the message, that of the service's
/// own at `own`. `text(&string, &message)` writes out the values, each with
/// `value(&string, &variant, &options, depth)`, and that what a table holds with
/// `table(&string, &variant, &how, &options, depth)`.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Log {
    pub heard: [(u32, u8); 2],
    pub service: u32,
    pub from: u32,
    pub own: u32,
    pub text: u32,
    pub value: (u32, u8),
    pub table: (u32, u8),
}

fn log(image: &Image) -> Result<Log> {
    let field = |i: &Instruction, what: Mnemonic, to: Register, base: Option<Register>| {
        (i.mnemonic() == what
            && i.op0_register() == to
            && i.op1_kind() == OpKind::Memory
            && !i.is_ip_rel_memory_operand()
            && base.is_none_or(|b| i.memory_base() == b))
        .then(|| i.memory_displacement32())
    };
    let called = |i: &Instruction| {
        (i.mnemonic() == Mnemonic::Call && i.op0_kind() == OpKind::NearBranch64)
            .then(|| i.near_branch_target() as u32)
    };
    // The one call with a depth, of the function that writes one value.
    let writes = |f: u32| -> Result<Option<(u32, u32)>> {
        let code = image.whole(f)?;
        let depth = code.iter().position(|i| {
            i.mnemonic() == Mnemonic::Mov
                && i.op0_register() == Register::R9D
                && i.op1_kind() == OpKind::Immediate32
        });
        let call = depth.and_then(|at| code[at..].iter().find_map(called));
        call.map(|call| Ok((f, image.nth_call(call, 0)?)))
            .transpose()
    };
    let methods = image.class(".?AVLogService@RBX@@")?;
    let (mut lines, mut values) = (Vec::new(), Vec::new());
    for slot in 0.. {
        let method = image
            .pe
            .derva::<u64>(methods + slot * 8)?
            .wrapping_sub(image.base) as u32;
        if !image.is_code(method) {
            break;
        }
        for i in image.whole(method)? {
            let heard = i.ip_rel_memory_address() as u32;
            if i.mnemonic() != Mnemonic::Lea
                || !i.is_ip_rel_memory_operand()
                || !image.is_code(heard)
            {
                continue;
            }
            let [tell] = image.calls(heard)?[..] else {
                continue;
            };
            let code = image.whole(tell)?;
            let number = |i, what| field(i, what, Register::EAX, None);
            let Some((at, own)) =
                (code.iter().enumerate()).find_map(|(at, i)| Some((at, number(i, Mnemonic::Cmp)?)))
            else {
                continue;
            };
            let from = (code[..at].iter().rev()).find_map(|i| number(i, Mnemonic::Mov));
            let service = (image.whole(heard)?.iter())
                .find_map(|i| field(i, Mnemonic::Mov, Register::RAX, Some(Register::RCX)));
            // The first field of the message is its kind.
            let (Some(from @ 1..), Some(service)) = (from, service) else {
                continue;
            };
            let mut writers = Vec::new();
            for call in code.iter().filter_map(called) {
                writers.extend(writes(call)?);
            }
            // A second call also has a constant in r9d. The value writer must
            // still call and be called by exactly one table writer below.
            if writers.len() > 1 {
                let value = image.value("/luau/log/value/0")?;
                writers.retain(|&(_, f)| f == value);
            }
            let places = (service, from, own);
            match writers[..] {
                [] => lines.push((heard, places)),
                [(text, value)] => values.push((heard, places, text, value)),
                _ => bail!("{heard:#x} has the writers {writers:x?}"),
            }
        }
    }
    let (&[(line, places)], &[(value, also, text, one)]) = (&lines[..], &values[..]) else {
        bail!("listeners {lines:x?} and {values:x?}")
    };
    ensure!(places == also, "listeners differ: {places:x?}, {also:x?}");
    let (service, from, own) = places;
    let calls =
        |f| Ok::<Vec<_>, anyhow::Error>(image.whole(f)?.iter().filter_map(called).collect());
    let mut tables = calls(one)?;
    tables.sort();
    tables.dedup();
    tables.retain(|&f| f != one && calls(f).is_ok_and(|calls| calls.contains(&one)));
    let [table] = tables[..] else {
        bail!("{one:#x} writes tables with {tables:x?}")
    };
    let room = |f| Ok::<_, anyhow::Error>((f, prologue(image, f)?));
    Ok(Log {
        heard: [room(line)?, room(value)?],
        service,
        from,
        own,
        text,
        value: room(one)?,
        table: room(table)?,
    })
}

/// Studio's Luau language server: the vftable of `RBX::LSP::LuauLSPServer`, the offset of the
/// `LSPService` field that points to it, the engine's `operator new`, the offset and vftable of the
/// base of `LanguageService` that takes the texts of open scripts, what the service calls for each
/// message of its script editor, and where it keeps the functor for its own to the editor. `request`
/// calls that for each message after it kept a request, whose class it looks up; with the vftable of a
/// completion.
/// `described(&out, docs, &symbol, options)` writes what Studio's documentation says of a symbol, a
/// text for each kind first; `hinted(&out, &docs, &symbol, ..)` does it for a parameter hint, whose
/// symbol can be missing. `active(part)` is `StudioService.ActiveScript`, and where that part is.
/// `kinds` are the two calls with which `maker(server, place, &functor)`, the server's constructor, asks
/// for the kind of its DataModel, and the one of `dispatch`. What the constructor leaves out for one that
/// is not edited are the types of the API and its checker, a `shared_ptr`, at the last two `fields` after
/// that of the DataModel, and the call `watch(server)`; `dispatch` leaves out the same types. At
/// `greeting` it keeps the message with which its editor began, until that has answered what it is asked.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Language {
    pub vftable: u32,
    pub server: u32,
    #[serde(default)]
    pub allocate: u32,
    #[serde(default)]
    pub texts: (u32, u32),
    #[serde(default)]
    pub described: (u32, u8),
    #[serde(default)]
    pub hinted: (u32, u8),
    #[serde(default)]
    pub active: (u32, u8, u32),
    #[serde(default)]
    pub dispatch: u32,
    #[serde(default)]
    pub client: u32,
    #[serde(default)]
    pub request: (u32, u32),
    #[serde(default)]
    pub kinds: [u32; 3],
    #[serde(default)]
    pub maker: u32,
    #[serde(default)]
    pub watch: u32,
    #[serde(default)]
    pub fields: [u32; 3],
    #[serde(default)]
    pub greeting: u32,
    /// `analyze(analyzer, &scripts)`, which checks the changed scripts, `mark(map, &out, &name)`, which
    /// adds one to those, `all(analyzer)`, which checks those now, and where the analyzer has the map,
    /// the number it waits for and its DataModel.
    #[serde(default)]
    pub analyze: (u32, u8),
    #[serde(default)]
    pub mark: u32,
    #[serde(default)]
    pub all: u32,
    #[serde(default)]
    pub changed: [u32; 3],
    #[serde(default)]
    pub callbacks: [(u32, u8); 2],
    /// The queued DataModel change callback and Studio's full analysis invalidation callback.
    #[serde(default)]
    pub refresh: [u32; 2],
}

/// The server's methods follow its message types, so the three that name themselves in the trace log
/// also place the ones that do not. The service's dispatcher loads the server before each call.
fn language_server(image: &Image) -> Result<Language> {
    let vftable = image.class(".?AVLuauLSPServer@LSP@RBX@@")?;
    let slots = image.pe.derva_slice::<u64>(vftable, 37)?;
    let method = |i: usize| slots[i].wrapping_sub(image.base) as u32;
    ensure!(
        (0..36).all(|i| image.is_code(method(i))) && !image.is_code(method(36)),
        "the language server has other than 36 methods"
    );
    let dispatcher = image.user("LSPService::TextDocument_didChange")?;
    let described = image.user("API Documentation isn't installed properly. Please check build log to see the error message.")?;
    let table = image.pe.exception()?.image();
    for (slot, text) in [
        (6, "[FLog::LSPTrace] Server noticed document did open!"),
        (7, "[FLog::LSPTrace] Server noticed document did change!"),
        (8, "[FLog::LSPTrace] Server noticed document did close!"),
    ] {
        ensure!(
            (image.users(text)?.iter())
                .filter_map(|f| table.binary_search_by_key(f, |f| f.BeginAddress).ok())
                .any(|f| crate::pe::function_entry(image.pe, &table[f]) == method(slot)),
            "language server method {slot} is another one"
        );
    }
    let code = image.whole(dispatcher)?;
    let mut fields: Vec<_> = (code.windows(4))
        .filter(|w| {
            w[3].mnemonic() == Mnemonic::Call
                && w[3].op0_kind() == OpKind::Memory
                && w[3].memory_displacement32() == 7 * 8
        })
        .flat_map(|w| &w[..3])
        .filter(|i| {
            i.mnemonic() == Mnemonic::Mov
                && i.op0_register() == Register::RCX
                && i.op1_kind() == OpKind::Memory
        })
        .map(|i| i.memory_displacement32())
        .collect();
    fields.dedup();
    let [server] = fields[..] else {
        bail!("the language server is at {fields:x?}")
    };
    // The service answers what it does not know through its functor for the editor, as the server
    // does with the functor it has at 8 what it finds.
    let callees = |code: &[Instruction]| -> HashSet<u64> {
        (code.iter())
            .filter(|i| i.mnemonic() == Mnemonic::Call && i.is_call_near())
            .map(|i| i.near_branch64())
            .collect()
    };
    let shared = callees(&image.whole(method(34))?);
    let clients: HashSet<_> = (code.windows(2))
        .filter(|w| {
            w[0].mnemonic() == Mnemonic::Lea
                && w[0].op0_register() == Register::RCX
                && !matches!(w[0].memory_base(), Register::RSP | Register::RBP)
                && w[1].is_call_near()
                && shared.contains(&w[1].near_branch64())
        })
        .map(|w| w[0].memory_displacement32())
        .collect();
    let [client] = clients.iter().copied().collect::<Vec<_>>()[..] else {
        bail!("the script service has {clients:x?} for its editor")
    };
    let [request] = image.callers(dispatcher)?[..] else {
        bail!("not one function calls the dispatcher")
    };
    let completion = image.class(".?AUCompletionRequest@LSP@RBX@@")?;
    // The initialize method begins with a copy of its message.
    let initialize = image.whole(method(3))?;
    let allocate = (initialize.iter())
        .find(|i| i.mnemonic() == Mnemonic::Call)
        .context("no call in the initialize method")?;
    let this = (initialize.iter())
        .find(|i| i.mnemonic() == Mnemonic::Mov && i.op1_register() == Register::RCX)
        .context("the initialize method does not keep its server")?;
    let greeting = (initialize.iter())
        .find(|i| i.mnemonic() == Mnemonic::Lea && i.memory_base() == this.op0_register())
        .context("the initialize method does not keep its message")?;
    let texts: Vec<_> = (image
        .vftables(image.text(".?AVLanguageService@RBX@@")? - 16)?
        .into_iter())
    .filter(|&(offset, vftable)| {
        offset > 0
            && (image.pe.derva_slice::<u64>(vftable, 5)).is_ok_and(|slots| {
                let code = |s: &u64| image.is_code(s.wrapping_sub(image.base) as u32);
                slots[..4].iter().all(code) && !code(&slots[4])
            })
    })
    .collect();
    let [texts] = texts[..] else {
        bail!(
            "LanguageService has {} bases with four methods",
            texts.len()
        );
    };
    // After the check of the stack comes the lookup. Only a hint does two: what each parameter is.
    let lookup = image.nth_call(described, 1)?;
    let twice = |f: &u32| {
        let is = |i: &&Instruction| i.is_call_near() && i.near_branch_target() as u32 == lookup;
        (image.whole(*f)).is_ok_and(|code| code.iter().filter(is).count() == 2)
    };
    let hinted: Vec<_> = (image.callers(lookup)?.into_iter()).filter(twice).collect();
    let [hinted] = hinted[..] else {
        bail!("{hinted:x?} look up a function with its parameters")
    };
    // The first code the descriptor is made with is its method, or the getter of a property.
    let bound = |name: &str| {
        (image.whole(image.user(name)?)?.iter())
            .filter(|i| i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand())
            .map(|i| i.ip_rel_memory_address() as u32)
            .find(|&at| image.is_code(at))
            .with_context(|| format!("{name} has no method"))
    };
    let getter = bound("ActiveScript")?;
    let callback = |name| -> Result<_> {
        let at = bound(name)?;
        Ok((at, prologue(image, at)?))
    };
    let part = (image.whole(getter)?.iter())
        .find(|i| i.mnemonic() == Mnemonic::Add && i.op0_register() == Register::RCX)
        .context("ActiveScript's getter does not look for its service")?
        .immediate32to64();
    // 3 is the DataModel before any place, 0 the edited place.
    let asks = |code: &[Instruction], kind: Mnemonic| -> Vec<(u32, u64)> {
        (code.windows(2))
            .filter(|w| {
                w[0].op0_kind() == OpKind::NearBranch64
                    && w[0].mnemonic() == Mnemonic::Call
                    && w[1].mnemonic() == kind
                    && w[1].op0_register() == Register::EAX
                    && (kind == Mnemonic::Test || w[1].immediate32() == 3)
            })
            .map(|w| (w[0].ip32(), w[0].near_branch64()))
            .collect()
    };
    let makers: Vec<_> = (image.referencing(&[vftable])?.remove(0).into_iter())
        .filter_map(|f| {
            let code = image.whole(f).ok()?;
            // Some builds group kinds 3 and 5 by subtracting 3 and masking bit 1.
            let mut first = asks(&code, Mnemonic::Cmp);
            first.extend(
                code.windows(3)
                    .filter(|w| {
                        w[0].is_call_near()
                            && w[1].code() == Code::Add_rm32_imm8
                            && w[1].op0_register() == Register::EAX
                            && w[1].immediate8to32() == -3
                            && w[2].code() == Code::Test_EAX_imm32
                            && w[2].immediate32() == !2
                    })
                    .map(|w| (w[0].ip32(), w[0].near_branch64())),
            );
            let [(first, kind)] = first[..] else {
                return None;
            };
            let mut edits = asks(&code, Mnemonic::Test);
            edits.retain(|a| a.1 == kind);
            (edits.len() == 1).then(|| (f, [(first, kind), edits[0]]))
        })
        .collect();
    let [(maker, [(first, kind), (second, _)])] = makers[..] else {
        bail!("{} functions make the language server", makers.len());
    };
    let mut told = asks(&image.whole(dispatcher)?, Mnemonic::Test);
    told.retain(|a| a.1 == kind);
    let [(told, _)] = told[..] else {
        bail!("a message of the script editor asks {told:x?} for the kind of a DataModel");
    };
    let kinds = [first, second, told];
    let code = image.whole(maker)?;
    let after = |at: u32| code.iter().skip_while(move |i| i.ip32() <= at);
    let place = (code.iter().rfind(|i| i.ip32() < kinds[1]))
        .filter(|i| i.op0_register() == Register::RCX && i.op1_kind() == OpKind::Memory)
        .context("the language server does not keep its DataModel")?;
    let kept = |i: &&Instruction| {
        i.mnemonic() == Mnemonic::Mov
            && i.op0_kind() == OpKind::Memory
            && i.op1_kind() == OpKind::Register
            && i.memory_base() == place.memory_base()
    };
    let types = (after(kinds[0]).find(kept)).context("the language server has no types")?;
    let watch = (after(kinds[1]).find(|i| i.is_call_near()))
        .context("the language server watches no texts")?;
    let checker: Vec<_> = (after(kinds[1]).filter(kept))
        .map(|i| i.memory_displacement32())
        .collect();
    let [checker, count] = checker[..] else {
        bail!("the language server keeps {checker:x?} for an edited place")
    };
    ensure!(count == checker + 8, "the checker is no shared_ptr");
    // The analyzer adds the size of its map to the number of scripts it waits for, takes the map and
    // checks what was in it.
    let all = image.user("requestAnalyzeAllDirtyScripts")?;
    let named = image.users("LuauScriptAnalyzerService")?;
    let code = image.whole(all)?;
    let analyze: Vec<_> = (code.iter())
        .filter(|i| i.is_call_near() && named.contains(&(i.near_branch_target() as u32)))
        .map(|i| i.near_branch_target() as u32)
        .collect();
    let [analyze] = analyze[..] else {
        bail!("{analyze:x?} check the changed scripts")
    };
    let (size, waits) = (code.windows(2))
        .find(|w| {
            w[0].mnemonic() == Mnemonic::Mov
                && w[1].mnemonic() == Mnemonic::Add
                && w[1].op0_kind() == OpKind::Memory
                && w[0].op0_register() == w[1].op1_register()
                && w[0].memory_base() == w[1].memory_base()
        })
        .map(|w| (w[0].memory_displacement32(), w[1].memory_displacement32()))
        .context("the analyzer does not count what it checks")?;
    let model = (code.windows(2))
        .find(|w| {
            w[0].mnemonic() == Mnemonic::Mov
                && w[0].op0_register() == Register::RCX
                && w[0].op1_kind() == OpKind::Memory
                && w[1].mnemonic() == Mnemonic::Add
                && w[1].op0_register() == Register::RCX
        })
        .context("the analyzer does not look at its DataModel")?;
    let changed = [size - 0x10, waits, model[0].memory_displacement32()];
    // A script that changes in an edited place is marked in the map.
    let marks: HashSet<_> = (image.callers(kind as u32)?.into_iter())
        .filter_map(|f| {
            let code = image.whole(f).ok()?;
            let map = code.iter().position(|i| {
                i.mnemonic() == Mnemonic::Lea
                    && i.op0_register() == Register::RCX
                    && i.memory_displacement32() == changed[0]
            })?;
            // It writes into what it gets for the name whether the script is gone.
            let call = map + code[map..].iter().position(|i| i.is_call_near())?;
            let gone = code.get(call + 2)?;
            (gone.op0_kind() == OpKind::Memory && gone.memory_displacement32() == 0x30)
                .then(|| code[call].near_branch_target() as u32)
        })
        .collect();
    let [mark] = marks.iter().copied().collect::<Vec<_>>()[..] else {
        bail!("{marks:x?} mark a script as changed")
    };
    Ok(Language {
        vftable,
        server,
        allocate: allocate.near_branch64() as u32,
        texts,
        described: (described, prologue(image, described)?),
        hinted: (hinted, prologue(image, hinted)?),
        active: (getter, prologue(image, getter)?, -part as u32),
        dispatch: dispatcher,
        client,
        request: (request, completion),
        kinds,
        maker,
        watch: watch.near_branch_target() as u32,
        fields: [
            place.memory_displacement32(),
            types.memory_displacement32(),
            checker,
        ],
        greeting: greeting.memory_displacement32(),
        analyze: (analyze, prologue(image, analyze)?),
        mark,
        all,
        changed,
        refresh: without("Luau type cache refresh", analysis_refresh(image)).unwrap_or_default(),
        callbacks: [
            callback("RegisterScriptAnalysisCallback")?,
            callback("DeregisterScriptAnalysisCallback")?,
        ],
    })
}

/// LanguageService queues two functors with the same shared_ptr. One requests a full
/// refresh (+ad0), the other marks the two DataModel interfaces dirty (+ad9, +ada).
fn analysis_refresh(image: &Image) -> Result<[u32; 2]> {
    let pattern = AhoCorasick::new([
        &b"\x48\x8b\x11\xb8\x01\0\0\0\x86\x82\xd0\x0a\0\0\xc3"[..],
        &b"\x48\x8b\x01\xc6\x80\xd9\x0a\0\0\x01\x48\x8b\x01\xc6\x80\xda\x0a\0\0\x01\xc3"[..],
    ])?;
    let mut found = [0; 2];
    for (lo, code) in crate::pe::code(image.pe) {
        for hit in pattern.find_iter(code) {
            let at = &mut found[hit.pattern().as_usize()];
            ensure!(*at == 0, "ambiguous analysis callback");
            *at = lo + hit.start() as u32;
        }
    }
    ensure!(!found.contains(&0), "different analysis callbacks");
    let slots = image.ro_pointer_slots_many(&found);
    let ([full], [dirty]) = (&slots[0][..], &slots[1][..]) else {
        bail!("analysis callbacks are not unique")
    };
    let table = image.pe.derva_slice::<u64>(*full, 8)?;
    ensure!(
        *dirty == full + 32 && table[1..4] == table[5..8],
        "different analysis functors"
    );
    Ok([*dirty, found[0]])
}

fn hang_monitor(image: &Image) -> Result<HangMonitor> {
    let asks = image.user(
        "[FLog::PluginHangMonitorLog] Native dialog is already open, skipping plugin hang check.",
    )?;
    // The list holds a table that begins with a jump there.
    let jumps = image.scan(&[asks], Mnemonic::Jmp)?.remove(0);
    let tables = image.ro_pointer_slots_many(&jumps).concat();
    let [table] = tables[..] else {
        bail!("{} tables with {asks:#x}", tables.len());
    };
    let [added] = image.users_of(table)?[..] else {
        bail!("not one function puts {table:#x} into a list");
    };
    let closed = |class| -> Result<u32> {
        Ok((*image.pe.derva::<u64>(image.class(class)?)? - image.base) as u32)
    };
    let edit = closed(".?AVAssetDataModelPluginHangMonitor@Studio@RBX@@")?;
    let test = closed(".?AVStandaloneDataModelPluginHangMonitor@Studio@RBX@@")?;
    ensure!(edit == test, "each monitor has an end of its own");
    // It ends the monitor first.
    let code = image.whole(edit)?;
    let monitor = (code.iter().take_while(|i| !i.is_call_near()))
        .find(|i| i.op0_register() == Register::RCX)
        .context("where the monitor is")?;
    ensure!(
        monitor.code() == Code::Add_rm64_imm32,
        "the monitor is not a member"
    );
    let monitor_end = image.nth_call(edit, 0)?;
    // The step's function ends as the monitor does, with the end of their connection.
    let ends = image.calls(monitor_end)?;
    let code = image.whole(asks)?;
    let mut steps = (code.iter())
        .filter(|i| i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand())
        .map(|i| i.ip_rel_memory_address() as u32)
        .filter(|&f| image.is_code(f))
        .filter(|&f| image.tail_jump(f).is_ok_and(|end| ends.contains(&end)));
    let stepped = steps.next().context("what the next step runs")?;
    let slot = image.whole(stepped)?;
    let slot = (slot.iter())
        .find(|i| {
            i.code() == Code::Mov_r64_rm64
                && i.memory_base() == Register::RCX
                && i.memory_displacement32() != 0
        })
        .context("where the step has the monitor")?;
    Ok(HangMonitor {
        added: (added, prologue(image, added)?),
        asks: (asks, prologue(image, asks)?),
        closed: (edit, prologue(image, edit)?),
        monitor: monitor.immediate32(),
        stepped: (stepped, prologue(image, stepped)?),
        slot: slot.memory_displacement32(),
    })
}

fn cancel(image: &Image) -> Result<(u32, u32)> {
    let manager = image.class(".?AVCancellableDialogManager@Studio@RBX@@")?;
    let slots = image.pe.derva_slice::<u64>(manager, 16)?;
    let method = |text| -> Result<(usize, u32)> {
        let f = image.user(text)?;
        let slot = (slots.iter()).position(|&s| s == image.base + u64::from(f));
        Ok((slot.context("no method of the dialog's manager")?, f))
    };
    let (ready, _) = method("[FLog::CancellableDialogManager] onPluginInitialized invoked")?;
    let (_, cancel) = method(
        "[FLog::CancellableDialogManager] Cancel invoked. Stop will be requested for the StopSource",
    )?;
    Ok((manager + 8 * ready as u32, cancel))
}

/// Its step ends with the renderer's four colors, each of which only stores what it is given.
fn selection_colors(image: &Image) -> Result<u32> {
    let slot = image.class(".?AVSelectionColorController@Studio@RBX@@")? + 8;
    let step = (*image.pe.derva::<u64>(slot)? - image.base) as u32;
    let calls = image.calls(step)?;
    let last = calls.last_chunk::<4>().context("it calls too little")?;
    for &color in last {
        let code = image.decode(color)?;
        ensure!(
            code.len() == 3 && code[1].is_ip_rel_memory_operand(),
            "{color:#x} does more than store a color"
        );
    }
    Ok(step)
}

fn font_file(image: &Image, load: u32) -> Result<[u32; 3]> {
    // At the read the path is a std::string in rdx, possibly copied from rsi.
    // Either size < 16 or size <= 15 selects its inline bytes. Keep the four-byte
    // LEA of the result, whose position on the stack varies.
    let code = image.whole(load)?;
    let mut reads = code.windows(7).filter_map(|w| {
        let [copy, cmp, skip, data, align, out, read] = w else {
            unreachable!()
        };
        let path = cmp.memory_base();
        let in_rdx = path == Register::RDX
            || (copy.mnemonic() == Mnemonic::Mov
                && copy.op0_register() == Register::RDX
                && copy.op1_register() == path);
        (in_rdx
            && cmp.code() == Code::Cmp_rm64_imm8
            && cmp.memory_displacement32() == 24
            && matches!(
                (skip.mnemonic(), cmp.immediate8()),
                (Mnemonic::Jb, 16) | (Mnemonic::Jbe, 15)
            )
            && skip.near_branch64() == align.ip()
            && data.code() == Code::Mov_r64_rm64
            && data.op0_register() == Register::RDX
            && data.memory_base() == path
            && data.memory_displacement32() == 0
            && align.mnemonic() == Mnemonic::Xor
            && align.op0_register() == Register::R8D
            && align.op1_register() == Register::R8D
            && out.code() == Code::Lea_r64_m
            && out.op0_register() == Register::RCX
            && out.memory_base() == Register::RBP
            && out.len() == 4
            && read.code() == Code::Call_rel32_64
            && read.ip() == cmp.ip() + 17)
            .then_some((cmp.ip32(), read.near_branch64() as u32))
    });
    let (at, read) = reads.next().context("missing fallback font read")?;
    ensure!(reads.next().is_none(), "several fallback font reads");
    let call = |f, before: &[u8]| -> Result<(u32, u32)> {
        let code = image.whole(f)?;
        let mut found = code.iter().filter(|i| i.is_call_near()).filter_map(|i| {
            let at = i.ip() as u32 - before.len() as u32;
            (image.pe.derva_slice::<u8>(at, before.len()).ok()? == before)
                .then_some((at, i.near_branch_target() as u32))
        });
        let single = found.next().context("missing file call")?;
        ensure!(found.next().is_none(), "several file calls");
        Ok(single)
    };
    // read opens the file and passes the stream to a second reader. After a successful
    // read it hands size, bytes, result and a deleter in r9 to the shared buffer.
    let (_, stream) = call(read, b"\x4c\x8b\xc3\x48\x8b\xd0\x48\x8b\xcf")?;
    let buffer = match call(stream, b"\x4d\x8b\xc7\x48\x8b\xd6\x48\x8b\xcb") {
        Ok((_, buffer)) => buffer,
        Err(_) => {
            let buffer = image.value("/luau/fonts/file/2")?;
            ensure!(
                image.calls(stream)?.contains(&buffer),
                "no shared buffer in the stream"
            );
            buffer
        }
    };
    Ok([at, read, buffer])
}

fn fonts(image: &Image) -> Result<Fonts> {
    let load = image.user("Failed to read fallback font file")?;
    let direct = |code: &[Instruction]| -> Vec<u32> {
        (code.iter().filter(|i| i.is_call_near()))
            .map(|i| i.near_branch_target() as u32)
            .collect()
    };
    let [draws] = image.callers(load)?[..] else {
        bail!("fonts load in several places");
    };
    let mut code = image.whole(draws)?;
    let at =
        (code.iter()).position(|i| i.is_call_near() && i.near_branch_target() == u64::from(load));
    code.truncate(at.unwrap());
    let [.., new, has, get] = direct(&code)[..] else {
        bail!("no switch before it");
    };
    let modules = (code.iter())
        .rfind(|i| i.op0_register() == Register::RCX && i.op1_kind() == OpKind::Memory)
        .context("it is asked for nothing")?
        .memory_displacement64() as u32;
    // Asked where the engine decides whether a view needs a picture. It does part of what `load` does.
    let parts = direct(&image.whole(load)?);
    let mut asked = HashSet::new();
    for f in image.callers(new)? {
        let calls = direct(&image.whole(f)?);
        asked.extend((calls.windows(3).filter(|w| w[..2] == [get, new])).map(|w| w[2]));
    }
    asked.retain(|&f| {
        let calls = direct(&image.whole(f).unwrap_or_default());
        !calls.is_empty() && calls.iter().all(|f| parts.contains(f))
    });
    let direct_load = matches!(code.as_slice(), [.., call, pass] if call.is_call_near()
        && call.near_branch_target() == u64::from(get)
        && pass.op0_register() == Register::RCX && pass.op1_register() == Register::RAX);
    ensure!(
        asked.len() == 1 || (asked.is_empty() && direct_load),
        "no single font loading path"
    );
    let missing = asked.into_iter().next();
    let mut layers = image.users("Rendering")?;
    let asks = image.callers(get)?;
    layers.retain(|f| asks.contains(f));
    let [layer] = layers[..] else {
        bail!("no layer that lays out its labels");
    };
    let code = image.whole(layer)?;
    let marks = code.windows(2).filter(|w| w[1].is_call_near());
    let (drawn, mark) = (marks.map(|w| (w[0].memory_displacement64(), w[1].near_branch_target())))
        .find(|&(_, f)| {
            let one = image.whole(f as u32).unwrap_or_default();
            matches!(one[..], [set, back] if back.mnemonic() == Mnemonic::Ret
                && set.memory_base() == Register::RCX
                && set.op1_kind() == OpKind::Immediate8
                && image.pe.derva::<[u8; 2]>(back.next_ip() as u32).is_ok_and(|free| *free == [0xcc; 2]))
        })
        .context("a layer marks nothing")?;
    let skip = (code.windows(2))
        .find(|w| w[0].mnemonic() == Mnemonic::Cmp && w[0].memory_displacement64() == drawn)
        .map(|w| w[1])
        .filter(|i| i.mnemonic() == Mnemonic::Je && i.len() == 6)
        .context("a layer lays its labels out whether it was drawn or not")?
        .ip() as u32;
    // The loader itself tests the same pending count on builds without
    // the separate question. It follows get directly in the frame.
    let flying = (image.whole(missing.unwrap_or(load))?.windows(3))
        .find(|w| {
            w[0].code() == Code::Mov_r64_rm64
                && w[1].mnemonic() == Mnemonic::Add
                && w[1].op1_kind() == OpKind::Immediate8to64
                && w[1].op0_register() == w[0].op0_register()
                && w[2].mnemonic() == Mnemonic::Cmp
                && w[2].memory_base() == w[1].op0_register()
        })
        .map(|w| (w[0].memory_displacement32(), w[1].immediate8to64() as u32))
        .context("no count of the fonts on their way")?;
    let mut answers = Vec::new();
    for f in image.users("Typesetting is not enabled in this DataModel")? {
        let code = image.whole(f)?;
        let typesetter = direct(&code).windows(2).find(|w| w[0] == get).map(|w| w[1]);
        let measured = code.windows(2).find(|w| {
            w[0].op0_register() == Register::R8
                && w[0].op1_kind() == OpKind::Memory
                && w[1].is_call_near_indirect()
        });
        answers.extend(typesetter.zip(measured).map(|(t, w)| {
            let [layout, measure] = [&w[0], &w[1]].map(|i| i.memory_displacement32());
            (f, layout, t, measure)
        }));
    }
    let [(answer, layout, typesetter, measure)] = answers[..] else {
        bail!("no answer with a text's size");
    };
    // Who asks waits for the text's own fonts first, with a function object for each.
    let [asks] = image.callers(answer)?[..] else {
        bail!("texts are measured for several");
    };
    let calls = direct(&image.whole(asks)?);
    let at = calls.iter().position(|&f| f == answer).unwrap();
    let later = (calls[..at].iter().rev())
        .filter_map(|&f| image.whole(f).ok())
        .flatten()
        .filter(|i| i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand())
        .filter_map(|i| image.pe.derva::<u64>(i.memory_displacement64() as u32).ok())
        .filter_map(|f| image.whole(f.checked_sub(image.base)? as u32).ok())
        .find_map(|code| {
            let calls = direct(&code);
            (calls.iter().enumerate()).find_map(|(i, f)| calls[..i].contains(f).then_some(*f))
        })
        .context("nothing answers later")?;
    Ok(Fonts {
        modules,
        new,
        has,
        get,
        missing: missing.unwrap_or_default(),
        load,
        skip,
        mark: mark as u32,
        answer: (answer, prologue(image, answer)?),
        file: without("shared fallback fonts", font_file(image, load)),
        layout,
        typesetter,
        measure,
        later,
        flying,
    })
}

/// A warning of the engine's own scripts begins with "[Roblox][" and the name of the script, for which
/// `LogService` locks the `weak_ptr` in the data of the thread: `lock cmpxchg [count+8], r32`, then
/// `mov r64, [data+script]; mov r64, [data+script+8]`.
fn thread_script(image: &Image) -> Result<u32> {
    let code = image.whole(image.user("[Roblox][")?)?;
    let lock = (code.iter())
        .position(|i| {
            i.mnemonic() == Mnemonic::Cmpxchg
                && i.has_lock_prefix()
                && i.memory_displacement32() == 8
        })
        .context("the label locks nothing")?;
    code[lock..]
        .windows(2)
        .find_map(|w| {
            let at = w[0].memory_displacement32();
            (w.iter().all(|i| i.code() == Code::Mov_r64_rm64)
                && w[0].memory_base() != Register::None
                && w[0].memory_base() == w[1].memory_base()
                && w[1].memory_displacement32() == at + 8)
                .then_some(at)
        })
        .context("the label reads no script")
}

/// `PluginGui` names its id where it refuses `BindToClose`.
fn gui_id(image: &Image) -> Result<u32> {
    let f = image.user("PluginGui does not support bindable close callback. PluginGuiId: %s")?;
    let code = image.whole(f)?;
    let mut fields = code.iter().filter(|i| {
        i.mnemonic() == Mnemonic::Lea
            && i.op0_register() == Register::RCX
            && !i.is_ip_rel_memory_operand()
            && ![Register::RSP, Register::RBP].contains(&i.memory_base())
    });
    let id = fields.next().context("no field")?.memory_displacement64();
    ensure!(fields.next().is_none(), "more than one field");
    Ok(id as u32)
}

/// Studio's autosave asks the DataModel for its mark: movzx eax,[rcx+unsaved]; ret
fn unsaved(image: &Image) -> Result<u32> {
    let look = "[FLog::DataModelAutoSaver] DM is not dirty, skipping auto-save.";
    let mut asked = image.calls(image.user(look)?)?;
    asked.sort_unstable();
    asked.dedup();
    let marks = asked.into_iter().filter_map(|f| {
        let code = image.whole(f).ok()?;
        let (get, ret) = (code.first()?, code.last()?);
        (code.len() < 4 && get.code() == Code::Movzx_r32_rm8 && ret.code() == Code::Retnq)
            .then(|| get.memory_displacement32())
    });
    let [unsaved] = marks.collect::<Vec<_>>()[..] else {
        bail!("the autosave does not ask for one mark");
    };
    Ok(unsaved)
}

/// The mark's setter, xchg [rcx+unsaved],dl; ret, is what Team Create's button calls; the others are
/// known by their texts.
fn unsaved_by(image: &Image, unsaved: u32) -> Result<[u32; 5]> {
    let mut sets = image.calls(image.user("[FLog::Output] TurnOnTeamCreate Pressed")?)?;
    sets.sort_unstable();
    sets.dedup();
    sets.retain(|&f| {
        image.whole(f).is_ok_and(|code| {
            code.len() == 2
                && code[0].code() == Code::Xchg_rm8_r8
                && code[0].memory_base() == Register::RCX
                && code[0].memory_displacement32() == unsaved
                && code[1].code() == Code::Retnq
        })
    });
    let [set] = sets[..] else {
        bail!("no setter of the mark");
    };
    let code = image.pe.derva_slice::<u8>(set, 14)?;
    ensure!(code[7..] == [0xcc; 7], "no room for a detour");
    let [a, b] = image.range("requestAnalyzeAllDirtyScripts")?;
    let [c, d] =
        image.range("[FLog::ViewRbxInit] BindWorkspace, new datamodel %p, old datamodel: %p")?;
    Ok([set, a, b, c, d])
}

/// Adding and removing an instance can mark the place and recount BaseParts. Both ask the
/// same recursive question about the instance and its parents before they set the mark.
fn attributes(image: &Image, set: u32) -> Result<[u32; 4]> {
    let [changed] = image.users_of(image.class(".?AVAttributeChangedSignalData@RBX@@")?)?[..]
    else {
        bail!("no unique attribute signal");
    };
    let sets = image.callers(set)?;
    let mut checks = Vec::new();
    for f in image
        .users("BasePart")?
        .into_iter()
        .filter(|f| sets.contains(f))
    {
        for ask in image.calls(f)? {
            let code = image.whole(ask)?;
            if let Some(w) = code.windows(4).find(|w| {
                w[0].code() == Code::Mov_r64_rm64
                    && w[0].op0_register() == Register::RCX
                    && w[0].op1_kind() == OpKind::Memory
                    && w[1].mnemonic() == Mnemonic::Test
                    && w[2].mnemonic() == Mnemonic::Je
                    && w[3].is_call_near()
                    && w[3].near_branch_target() == u64::from(ask)
            }) {
                checks.push([ask, w[0].memory_displacement32()]);
            }
        }
    }
    let [[saved, parent], other] = checks[..] else {
        bail!("no pair of recursive checks")
    };
    ensure!(
        other == [saved, parent],
        "different tests for a saved instance"
    );
    ensure!(
        image.whole(changed)?.iter().any(|i| {
            i.code() == Code::Cmp_rm64_imm8
                && i.immediate8() == 0
                && i.memory_displacement32() == parent
                && parent != 0
        }),
        "the attribute signal doesn't check this parent"
    );
    Ok([changed, prologue(image, changed)?.into(), saved, parent])
}

/// After validation, the function raising ChildRemoved also writes the new Parent.
fn reparent(image: &Image, parent: u32) -> Result<[u32; 2]> {
    use Register::{RAX, RBX, RCX};
    let [at] = image.users_of(image.class(".?AVChildRemovedSignalData@RBX@@")?)?[..] else {
        bail!("no unique child removal")
    };
    let code = image.whole(at)?;
    let change = code
        .iter()
        .position(|i| {
            i.mnemonic() == Mnemonic::Mov && i.op0_register() == RBX && i.op1_register() == RCX
        })
        .context("child removal doesn't keep the change in rbx")?;
    let load = |i: &Instruction, reg, base, offset| {
        i.code() == Code::Mov_r64_rm64
            && i.op0_register() == reg
            && i.memory_base() == base
            && i.memory_index() == Register::None
            && i.memory_displacement32() == offset
    };
    ensure!(
        code[change..].windows(4).any(|w| {
            load(&w[0], RAX, RBX, 8)
                && load(&w[1], RCX, RBX, 32)
                && load(&w[2], RAX, RAX, 0)
                && w[3].code() == Code::Mov_rm64_r64
                && w[3].memory_displacement32() == parent
                && w[3].memory_base() == RCX
                && w[3].memory_index() == Register::None
                && w[3].op1_register() == RAX
        }),
        "child removal doesn't assign Parent from the change"
    );
    Ok([at, prologue(image, at)?.into()])
}

/// Changing Parent walks the children twice. Before the assignment it tells the old ancestors
/// via Instance slot 62, and after it tells the new ones via slot 61. Destruction only removes.
fn move_calls(
    image: &Image,
    change: u32,
    parent: u32,
    tree: &PatchTree,
    refuse: u32,
) -> Result<[u32; 6]> {
    ensure!(
        parent == 0x60 && tree.children == 0x70,
        "different Instance layout"
    );
    let set = tree.look[7][0];
    let check =
        image.user("Attempt to set parent of {} to {} would result in circular reference")?;
    let may = image.only_call(set, check)?;
    ensure!(
        may < image.only_call(set, change)?,
        "check after parent change"
    );
    let mut walks = Vec::new();
    for f in image.calls(change)? {
        let code = image.whole(f)?;
        if code
            .iter()
            .any(|i| i.is_call_near() && i.near_branch_target() == u64::from(f))
            && [0x10, parent, tree.children].into_iter().all(|field| {
                code.iter().any(|i| {
                    i.code() == Code::Mov_r64_rm64
                        && i.memory_base() != Register::RSP
                        && i.memory_displacement32() == field
                })
            })
        {
            for i in code.iter().filter(|i| i.code() == Code::Call_rm64) {
                let slot = i.memory_displacement32();
                if matches!(slot, 488 | 496) {
                    walks.push((f, slot / 8));
                }
            }
        }
    }
    let [(leaves, 62), (comes, 61)] = walks[..] else {
        bail!("different descendant walks");
    };
    let mut from = image.callers(leaves)?;
    from.retain(|&f| f != leaves && f != change);
    let [destroy] = from[..] else {
        bail!("no single removal outside Parent")
    };
    let slot = image.class(".?AVInstance@RBX@@")? + 62 * 8;
    let removed = (*image.pe.derva::<u64>(slot)? - image.base) as u32;
    let [listener] = image.calls(removed)?[..] else {
        bail!("no single removal listener")
    };
    Ok([
        may,
        image.only_call(change, leaves)?,
        image.only_call(destroy, leaves)?,
        image.only_call(change, comes)?,
        image.only_call(removed, listener)?,
        refuse,
    ])
}

/// Connect and Once check the workspace before posting to the next step. Wait has only the
/// cleanup queue. The function that builds its callback can be part of the one that decides.
fn event_calls(image: &Image, context: u32) -> Result<[u32; 12]> {
    let [work] = image.calls(context)?[..] else {
        bail!("different thread context")
    };
    let [read, tail] = image.whole(work)?[..] else {
        bail!("different current operation")
    };
    ensure!(
        read.code() == Code::Mov_r64_rm64
            && read.is_ip_rel_memory_operand()
            && read.op0_register() == Register::RCX
            && tail.is_jmp_short_or_near(),
        "different thread record"
    );
    let later = image.user("Maximum event re-entrancy depth (%d) exceeded for %s.%s")?;
    let [_, append, release, end] = image.calls(later)?[..] else {
        bail!("different event queue")
    };
    let mut listeners = Vec::new();
    let mut waits = Vec::new();
    let mut queues = Vec::new();
    for send in image.callers(later)? {
        let [caller] = image.callers(send)?[..] else {
            bail!("shared event callback")
        };
        let code = image.whole(send)?;
        let [queue] = code
            .iter()
            .filter(|i| {
                i.mnemonic() == Mnemonic::Lea
                    && !i.is_ip_rel_memory_operand()
                    && !matches!(i.memory_base(), Register::RSP | Register::RBP)
                    && (0x800..0x2000).contains(&i.memory_displacement32())
            })
            .map(Instruction::memory_displacement32)
            .collect::<Vec<_>>()[..]
        else {
            bail!("no single queue offset")
        };
        queues.push(queue);
        let body = image.whole(caller)?;
        // The second test of a workspace leads to the ordinary queue. Either a missing
        // workspace or a false result branches past that call.
        let checks = body
            .windows(5)
            .filter(|w| {
                w[0].mnemonic() == Mnemonic::Je
                    && w[1].op0_register() == Register::RCX
                    && w[1].op1_register() == Register::RAX
                    && w[2].is_call_near()
                    && w[3].mnemonic() == Mnemonic::Test
                    && w[3].op0_register() == Register::AL
                    && w[4].mnemonic() == Mnemonic::Je
                    && w[0].near_branch_target() == w[4].near_branch_target()
            })
            .collect::<Vec<_>>();
        if let [_, w] = checks[..] {
            let post = body
                .iter()
                .find(|i| {
                    i.ip() > w[4].ip() && i.ip() < w[4].near_branch_target() && i.is_call_near()
                })
                .context("no ordinary queue")?
                .near_branch_target() as u32;
            let ordinary = image
                .calls(post)?
                .into_iter()
                .filter(|&to| image.calls(to).is_ok_and(|c| c == [append, release, end]))
                .collect::<Vec<_>>();
            let [put] = ordinary[..] else {
                bail!("queues do not append alike")
            };
            listeners.push((w[2].ip() as u32, w[2].near_branch_target() as u32, put));
            continue;
        }
        ensure!(checks.is_empty(), "different workspace tests");
        let at = image.only_call(send, later)?;
        // Wait asks whether ScriptContext is already cleaning up. A newer compiler folds
        // the callback builder into Wait and adds another test branching the opposite way.
        let mut test = Vec::new();
        for w in body.windows(3).chain(code.windows(3)) {
            if w[0].is_call_near()
                && w[1].mnemonic() == Mnemonic::Test
                && w[1].op0_register() == Register::AL
                && w[2].mnemonic() == Mnemonic::Je
            {
                let f = image.whole(w[0].near_branch_target() as u32)?;
                if let [get, ret, ..] = &f[..]
                    && get.code() == Code::Movzx_r32_rm8
                    && get.memory_base() == Register::RCX
                    && get.memory_displacement32() == 0x199
                    && ret.mnemonic() == Mnemonic::Ret
                {
                    test.push(w[0].ip() as u32);
                }
            }
        }
        let [test] = test[..] else {
            bail!("different wait cleanup test")
        };
        let table = code
            .iter()
            .rev()
            .find(|i| {
                i.ip() < u64::from(at)
                    && i.mnemonic() == Mnemonic::Lea
                    && i.is_ip_rel_memory_operand()
            })
            .context("no wait callback")?;
        let entries = image
            .pe
            .derva_slice::<u64>(table.ip_rel_memory_address() as u32, 4)?;
        let [run, copy, drop] = [0, 1, 3].map(|n| entries[n].wrapping_sub(image.base) as u32);
        ensure!(
            entries[2] == 0
                && [run, copy, drop].into_iter().all(|f| image.is_code(f))
                && image
                    .whole(run)?
                    .iter()
                    .take(3)
                    .any(|i| i.code() == Code::Mov_r64_rm64
                        && i.memory_base() == Register::RCX
                        && i.memory_displacement32() == 8),
            "different wait callback"
        );
        waits.push([test, at, run, copy, drop]);
    }
    let [(a, defer, normal), (b, other, same)] = listeners[..] else {
        bail!("expected two event listeners")
    };
    let [[test, send, run, copy, drop]] = waits[..] else {
        bail!("expected one event wait")
    };
    queues.dedup();
    ensure!(
        queues.len() == 1 && defer == other && normal == same,
        "listeners disagree"
    );
    Ok([
        queues[0], a, b, test, send, defer, later, normal, work, run, copy, drop,
    ])
}

/// Both functions with the text ask `late(part + limits)` before they let threads go, one of them right
/// before the text.
fn due_threads(image: &Image) -> Result<DueThreads> {
    let text = "Cancelling remaining scheduled operations due to shutdown deadline being reached";
    let resume = image.users(text)?;
    let text = image.text(text)?;
    let codes = (resume.iter().map(|&f| image.whole(f))).collect::<Result<Vec<_>>>()?;
    let late = (codes.iter().flat_map(|code| code.windows(4)))
        .find(|w| w[0].is_call_near() && w[3].ip_rel_memory_address() as u32 == text)
        .context("nobody asks for the deadline")?[0]
        .near_branch_target();
    let limits = codes.iter().map(|code| {
        let call = code
            .iter()
            .position(|i| i.is_call_near() && i.near_branch_target() == late)?;
        (code[..call].iter().rev()).find_map(|i| match (i.op0_register(), i.mnemonic()) {
            (Register::RCX, Mnemonic::Lea) => Some(i.memory_displacement32()),
            (Register::RCX, Mnemonic::Add) => Some(i.immediate32to64() as u32),
            _ => None,
        })
    });
    let limits = limits
        .collect::<Option<Vec<_>>>()
        .context("where the deadline is")?;
    let [limits, other] = limits[..] else {
        bail!("{} functions resume threads", limits.len());
    };
    ensure!(limits == other, "two deadlines");
    let late = image.whole(late as u32)?;
    let field = |kind| {
        let field = (late.iter()).find(|i| i.mnemonic() == kind && i.op1_kind() == OpKind::Memory);
        field.map(|i| limits + i.memory_displacement32())
    };
    Ok(DueThreads {
        resume: [
            (resume[0], prologue(image, resume[0])?),
            (resume[1], prologue(image, resume[1])?),
        ],
        deadline: field(Mnemonic::Comisd).context("no deadline")?,
        limited: field(Mnemonic::Movzx).context("no mark of a deadline")?,
    })
}

/// `lua_newthread` ends with `userthread(L, thread)`, a member of the global state. Who makes a state sets it with
/// `lua_callbacks(L)->userthread = told`. `lua_resume` first has a function look whether the thread may go on:
/// `status == LUA_YIELD`.
fn leaving(image: &Image, newthread: u32, resume: u32) -> Result<[u32; 3]> {
    let code = image.pieces(newthread)?;
    let call = (code.iter())
        .rposition(|i| i.code() == Code::Call_rm64 && i.op0_kind() == OpKind::Register)
        .context("lua_newthread tells nobody")?;
    let told = (code[..call].iter())
        .rfind(|i| {
            i.code() == Code::Mov_r64_rm64
                && i.op1_kind() == OpKind::Memory
                && i.op0_register() == code[call].op0_register()
        })
        .context("lua_newthread loads nobody to tell")?;
    let code = image.pieces(image.nth_call(resume, 0)?)?;
    let status = (code.iter())
        .find(|i| i.code() == Code::Movzx_r32_rm8 && i.memory_base() == Register::RCX)
        .context("lua_resume reads no status")?;
    let yielded = (code.iter())
        .find(|i| i.mnemonic() == Mnemonic::Cmp)
        .context("lua_resume compares no status")?;
    ensure!(
        yielded.op0_register().full_register32() == status.op0_register()
            && yielded.try_immediate(1).is_ok_and(|n| n == 1),
        "lua_resume begins with another status"
    );
    let [member, status] = [told, status].map(|i| i.memory_displacement32());
    ensure!(status < 0x10, "a status at {status:x}");
    let makes = image.whole(image.user("Failed to create Lua state")?)?;
    // `mov rax, [L + global]; add rax, callbacks; ret`
    let callbacks = |i: &Instruction| {
        i.is_call_near().then_some(())?;
        let [_, add, end] = image.pieces(i.near_branch_target() as u32).ok()?[..] else {
            return None;
        };
        (add.op0_register() == Register::RAX && end.mnemonic() == Mnemonic::Ret).then_some(())?;
        u32::try_from(add.try_immediate(1).ok()?).ok()
    };
    let told = (makes.iter().enumerate())
        .find_map(|(at, i)| {
            let member = member.checked_sub(callbacks(i)?)?;
            let sets = |w: &&[Instruction]| {
                w[0].mnemonic() == Mnemonic::Lea
                    && w[1].code() == Code::Mov_rm64_r64
                    && w[1].memory_base() == Register::RAX
                    && w[1].memory_displacement32() == member
                    && w[1].op1_register() == w[0].op0_register()
            };
            let set = makes[at + 1..].windows(2).take(8).find(sets)?;
            Some(set[0].ip_rel_memory_address() as u32)
        })
        .context("who makes a Luau state sets nobody to tell")?;
    Ok([told, prologue(image, told)?.into(), status])
}

/// Studio queues the recovery on a worker before its file saver is busy. The queue
/// takes three addresses (task, name and result) and only this timer calls it.
fn recovery_queue(image: &Image) -> Result<(u32, u8)> {
    let start = image.user("[FLog::DataModelAutoSaver] Start auto-save")?;
    let code = image.whole(start)?;
    let address = |i: &Instruction, reg| i.mnemonic() == Mnemonic::Lea && i.op0_register() == reg;
    let queue = code
        .windows(4)
        .find(|w| {
            w[3].is_call_near()
                && address(&w[0], Register::R9)
                && address(&w[1], Register::R8)
                && address(&w[2], Register::RDX)
        })
        .context("the recovery task")?[3]
        .near_branch_target() as u32;
    ensure!(image.callers(queue)? == [start], "shared recovery queue");
    Ok((queue, prologue(image, queue)?))
}

fn recovery_mode(image: &Image) -> Result<u32> {
    let skipped = "[FLog::DataModelAutoSaver] Skipping auto-save because we are in playsolo";
    let text = image.text(skipped)?;
    let code = image.whole(image.user(skipped)?)?;
    let at = code
        .iter()
        .position(|i| i.is_ip_rel_memory_operand() && i.ip_rel_memory_address() as u32 == text)
        .context("no message for skipping recovery")?;
    // The test mode is a single integer. Zero jumps over the message and goes on to save.
    for [call, test, jump] in code[..at].array_windows().rev() {
        if call.is_call_near()
            && call.len() == 5
            && test.code() == Code::Test_rm32_r32
            && test.op0_register() == Register::EAX
            && test.op1_register() == Register::EAX
            && jump.mnemonic() == Mnemonic::Je
            && jump.near_branch_target() > code[at].ip()
            && let [get, padding @ .., end] = &image.decode(call.near_branch_target() as u32)?[..]
            && (get.code(), end.code()) == (Code::Mov_r32_rm32, Code::Retnq)
            && padding.iter().all(|i| i.mnemonic() == Mnemonic::Nop)
            && get.op0_register() == Register::EAX
            && get.memory_base() == Register::RCX
        {
            return Ok(call.ip() as u32);
        }
    }
    bail!("no test mode at the recovery timer")
}

/// Both binary chunk writers select level 9 or 20, then pass the level as
/// the fifth argument with the input size and data from the chunk.
fn recovery_zstd(image: &Image) -> Result<[u32; 4]> {
    let mut compressors = Vec::new();
    for writer in image.users("Chunk %s is too large to compress (%zu bytes)")? {
        let code = image.whole(writer)?;
        let levels = code
            .windows(3)
            .find(|w| {
                matches!(w[0].try_immediate(1), Ok(20))
                    && matches!(w[1].try_immediate(1), Ok(9))
                    && w[2].mnemonic() == Mnemonic::Cmovne
            })
            .context("chunk compression levels")?;
        let call = code
            .windows(6)
            .find(|w| {
                w[0].code() == Code::Mov_rm32_r32
                    && w[0].memory_base() == Register::RSP
                    && w[0].memory_displacement32() == 0x20
                    && w[0].op1_register() == levels[2].op0_register()
                    && w[1].op0_register() == Register::R9
                    && w[1].memory_displacement32() == 8
                    && w[2].op0_register() == Register::R8
                    && w[2].memory_base() == w[1].memory_base()
                    && w[5].is_call_near()
            })
            .context("compressed chunk")?;
        compressors.push(call[5].near_branch_target() as u32);
    }
    compressors.dedup();
    let [compress] = compressors[..] else {
        bail!("no common chunk compressor")
    };
    let [start, end] = image.range("DebugSimulateSerializeDataModelException")?;
    Ok([compress, prologue(image, compress)?.into(), start, end])
}

/// The two Zstd context initializers set up the same workspace and
/// allocator, then ask for processor features. Only leaf seven's EBX
/// contributes to the BMI test. The register holding it can differ.
fn zstd_cpu(image: &Image, compress: u32) -> Result<[[u32; 2]; 2]> {
    let table = image.pe.exception()?.image();
    let mut sites = [None; 2];
    let find = AhoCorasick::new([b"\x41\xb8\xd0\x10\0\0\xe8"])?; // clear the 4304-byte workspace
    for (lo, bytes) in crate::pe::code(image.pe) {
        for m in find.find_iter(bytes) {
            let at = lo + m.start() as u32;
            let Some(f) = table.get(table.partition_point(|f| f.EndAddress <= at)) else {
                continue;
            };
            if f.BeginAddress > at || at - f.BeginAddress > 256 {
                continue;
            }
            let code = image.whole(f.BeginAddress)?;
            let Some(query) = zstd_queries(&code) else {
                continue;
            };
            let index = usize::from(f.BeginAddress != compress);
            ensure!(
                sites[index].replace(query).is_none(),
                "multiple Zstd contexts"
            );
        }
    }
    let [Some(save), Some(join)] = sites else {
        bail!("missing Zstd context")
    };
    Ok([save, join])
}

fn zstd_queries(code: &[Instruction]) -> Option<[u32; 2]> {
    let mut queries = code
        .iter()
        .enumerate()
        .filter(|(_, i)| i.mnemonic() == Mnemonic::Cpuid);
    let (a, first) = queries.next()?;
    let (b, _) = queries.next()?;
    let (c, last) = queries.next()?;
    let zero = |i: &Instruction, reg| {
        i.mnemonic() == Mnemonic::Xor && i.op0_register() == reg && i.op1_register() == reg
    };
    let init = code.get(a.checked_sub(4)?..a)?;
    let final_query = &code[c.checked_sub(4)?..c];
    let test = code
        .get(c + 1..)?
        .iter()
        .take(6)
        .find(|i| i.mnemonic() == Mnemonic::Test)?;
    let reg = test.op0_register().full_register32();
    let supports =
        code.get(c + 1..)?.iter().take(10).any(|i| {
            i.code() == Code::Bt_rm32_imm8 && i.immediate8() == 8 && i.op0_register() == reg
        });
    let flags = reg == Register::EBX
        || (code[c + 1].op0_register() == reg
            && code[c + 1].op1_register() == Register::EBX
            && code[c + 1].mnemonic() == Mnemonic::Mov);
    (queries.next().is_none()
        && first.len() == 2
        && init.windows(3).any(|w| {
            zero(&w[0], Register::EAX)
                && zero(&w[1], Register::ECX)
                && w[2].code() == Code::Movsd_xmm_xmmm64
        })
        && (init[3].mnemonic() == Mnemonic::Movsd
            || zero(&init[3], Register::R9D)
            || zero(&init[3], Register::R12D)
            || (init[3].op0_register() == Register::R8D
                && init[3].try_immediate(1).ok() == Some(1)))
        && code[a + 1..b].iter().any(|i| {
            i.mnemonic() == Mnemonic::Jl
                && (code[b + 1].ip()..=final_query[0].ip()).contains(&i.near_branch_target())
        })
        && final_query[0].code() == Code::Cmp_rm32_imm8
        && final_query[0].immediate8() == 7
        && final_query[1].mnemonic() == Mnemonic::Jl
        && final_query[2..].iter().any(|i| zero(i, Register::ECX))
        && final_query[2..].iter().any(|i| {
            i.code() == Code::Mov_r32_imm32
                && i.op0_register() == Register::EAX
                && i.immediate32() == 7
        })
        && last.next_ip32() - final_query[0].ip32() == 15
        && test.code() == Code::Test_rm8_imm8
        && test.immediate8() == 8
        && flags
        && supports)
        .then_some([first.ip32(), final_query[0].ip32()])
}

fn gives_way(image: &Image, save: &[Instruction]) -> Result<GivesWay> {
    let text = image.text("Chunk %s is too large to compress (%zu bytes)")?;
    let mut found = Vec::new();
    for writer in image.users_of(text)? {
        let code = image.whole(writer)?;
        let refuse = code.windows(2).find(|w| {
            w[0].mnemonic() == Mnemonic::Lea
                && w[0].op0_register() == Register::RCX
                && w[0].is_ip_rel_memory_operand()
                && w[0].ip_rel_memory_address() == u64::from(text)
                && w[1].is_call_near()
        });
        found.push(refuse.context("what refuses a chunk")?[1].near_branch_target() as u32);
    }
    found.dedup();
    let [refuse] = found[..] else {
        bail!("chunks are refused in several ways")
    };
    // `mov dword [out], 1; mov byte [out+4], 1; mov byte [out+0x38], 0`
    let sets = |i: &Instruction, at: u32, value: u64| {
        i.mnemonic() == Mnemonic::Mov
            && i.op0_kind() == OpKind::Memory
            && i.memory_displacement32() == at
            && i.try_immediate(1).is_ok_and(|n| n == value)
    };
    ensure!(
        save.windows(3)
            .any(|w| sets(&w[0], 0, 1) && sets(&w[1], 4, 1) && sets(&w[2], 0x38, 0)),
        "a copy that isn't needed has another result"
    );
    // `cmp byte [error+0x30], 0; je over; lea rcx, [error]; call forget`
    let mut forget: Vec<_> = (save.windows(4))
        .filter(|w| {
            w[0].code() == Code::Cmp_rm8_imm8
                && w[1].mnemonic() == Mnemonic::Je
                && w[2].mnemonic() == Mnemonic::Lea
                && w[2].op0_register() == Register::RCX
                && w[2].memory_base() == w[0].memory_base()
                && w[2].memory_displacement32().wrapping_add(0x30) == w[0].memory_displacement32()
                && w[3].is_call_near()
        })
        .map(|w| w[3].near_branch_target() as u32)
        .collect();
    forget.dedup();
    let [forget] = forget[..] else {
        bail!("errors are dropped in several ways")
    };
    let failed = image.user("Failed to serialize DataModel")?;
    Ok(GivesWay {
        refuse,
        failed: (failed, prologue(image, failed)?),
        forget,
    })
}

fn server_test(image: &Image) -> Result<ServerTest> {
    let asked = image.user("[FLog::StudioTestService] Handling request to start test")?;
    let save = image.user("Studio.App.RobloxStudioVerbs.StartServerSaveFailure")?;
    Ok(ServerTest {
        asked: (asked, prologue(image, asked)?),
        failed: image.user("[FLog::StudioTestService] Handling test failed to start")?,
        save: (save, prologue(image, save)?),
    })
}

fn place_copy(image: &Image) -> Result<(u32, u8)> {
    let copy = image.user("DebugSimulateSerializeDataModelException")?;
    // `mov rax, [job+8]; cmp byte [rax], 0`: whether the request is for text.
    ensure!(
        image.whole(copy)?.windows(2).any(|w| {
            w[0].code() == Code::Mov_r64_rm64
                && w[0].memory_displacement32() == 8
                && w[1].code() == Code::Cmp_rm8_imm8
                && w[1].memory_base() == w[0].op0_register()
                && w[1].memory_displacement32() == 0
        }),
        "a job without its request"
    );
    Ok((copy, prologue(image, copy)?))
}

fn place_upload(image: &Image) -> Result<(u32, u8)> {
    let slot = image.class(".?AVDataModelSerialize@RBX@@")? + 3 * 8;
    let upload = (*image.pe.derva::<u64>(slot)? - image.base) as u32;
    // The entire prefix also fits in one move to a register.
    ensure!(
        image.whole(upload)?.iter().any(|i| {
            i.code() == Code::Mov_r64_imm64 && i.immediate64() == u64::from_le_bytes(*b"assetid=")
        }) || image.users("assetid=")?.contains(&upload),
        "the serializer's third method reads no place from its address"
    );
    Ok((upload, prologue(image, upload)?))
}

/// The first it does with its object is to lock it and to look whether it has a save, right before the
/// lock.
fn saver(image: &Image) -> Result<Saver> {
    let save = image.user(
        "[FLog::DataModelLocalFileSaver] Saving in progress. Existing type: {}. Requested type: {}",
    )?;
    let code = image.whole(save)?;
    // The setup of the third argument can come before or after the address in rdx.
    let busy = code.windows(6).find_map(|w| {
        let busy = w[5].memory_displacement32();
        (w[3].is_call_near()
            && w[5].mnemonic() == Mnemonic::Cmp
            && w[5].op0_kind() == OpKind::Memory
            && w[5].memory_size().size() == 1
            && w[..2].iter().any(|i| {
                i.mnemonic() == Mnemonic::Lea
                    && i.op0_register() == Register::RDX
                    && i.memory_base() == w[5].memory_base()
                    && i.memory_displacement32() == busy + 8
            }))
        .then_some(busy)
    });
    let busy = busy.context("the saver does not look whether it is busy")?;
    // `lea rdx, [first]; mov rcx, saver; call bytes`, later `cmp dword [request+kind], 0; jne over` and
    // there `lea rcx, [first]; call drop`.
    let (first, kind) = (code.windows(2))
        .find_map(|w| {
            let over = w[1].near_branch_target();
            let over = code.iter().position(|i| i.ip() == over)?;
            let drop = code.get(over..over + 2)?;
            (w[0].code() == Code::Cmp_rm32_imm8
                && w[0].op0_kind() == OpKind::Memory
                && w[1].mnemonic() == Mnemonic::Jne
                && w[1].near_branch_target() > w[1].ip()
                && drop[0].mnemonic() == Mnemonic::Lea
                && drop[0].op0_register() == Register::RCX
                && drop[1].is_call_near())
            .then(|| (drop, w[0].memory_displacement32()))
        })
        .context("the saver does not ask for the kind")?;
    let at = (code.iter())
        .position(|i| {
            i.mnemonic() == Mnemonic::Lea
                && i.op0_register() == Register::RDX
                && i.memory_base() == first[0].memory_base()
                && i.memory_displacement32() == first[0].memory_displacement32()
        })
        .context("the first bytes")?;
    let bytes = (code[at..].iter())
        .find(|i| i.is_call_near())
        .context("who gives the bytes")?
        .near_branch_target() as u32;
    // `cmp byte [out+there], 0; je; movsxd rax, dword [out]; lea rdx, [table]; call [table+8*rax]`
    let drop = image.whole(first[1].near_branch_target() as u32)?;
    let (there, table) = (drop.windows(4))
        .find_map(|w| {
            (w[0].code() == Code::Cmp_rm8_imm8
                && w[2].mnemonic() == Mnemonic::Movsxd
                && w[2].memory_displacement32() == 0
                && w[3].is_ip_rel_memory_operand())
            .then(|| {
                (
                    w[0].memory_displacement32(),
                    w[3].ip_rel_memory_address() as u32,
                )
            })
        })
        .context("what drops the bytes")?;
    let string = (*image.pe.derva::<u64>(table + 8)? - image.base) as u32;
    let string = image.whole(string)?;
    ensure!(
        string.windows(2).take(6).any(|w| {
            w[0].mnemonic() == Mnemonic::Cmp
                && matches!(
                    (w[0].try_immediate(1), w[1].mnemonic()),
                    (Ok(16), Mnemonic::Jb) | (Ok(15), Mnemonic::Jbe)
                )
        }),
        "the second kind is no string"
    );
    let recovery_zstd = without("recovery compression", recovery_zstd(image));
    Ok(Saver {
        recovery_queue: without("queued recovery copies", recovery_queue(image)),
        recovery_mode: without("recovery during a test", recovery_mode(image)),
        recovery_zstd,
        zstd_cpu: recovery_zstd
            .and_then(|[compress, ..]| without("Zstd features", zstd_cpu(image, compress))),
        server_file: without(
            "server copy compression",
            image.range("serializeDataModel() took %.2f s"),
        ),
        save: (save, prologue(image, save)?),
        busy,
        bytes: (bytes, prologue(image, bytes)?),
        copy: without("changes right before a save", place_copy(image)),
        upload: without("changes right before a publish", place_upload(image)),
        gives_way: without("recovery copies that give way", gives_way(image, &code)),
        kind,
        there,
    })
}

fn place_text(image: &Image) -> Result<PlaceText> {
    let near = |code: &[Instruction]| -> Vec<(u32, u32)> {
        (code.iter().filter(|i| i.is_call_near()))
            .map(|i| (i.ip32(), i.near_branch_target() as u32))
            .collect()
    };
    let calls = |f: u32| -> Result<Vec<u32>> {
        let calls = near(&image.pieces(f)?);
        Ok(calls.into_iter().map(|c| c.1).collect())
    };
    let open = image.user("<null></null>")?;
    let save = near(&image.whole(image.user("DebugSimulateSerializeDataModelException")?)?);
    let at = (save.iter())
        .position(|c| calls(c.1).is_ok_and(|calls| calls.contains(&open)))
        .context("a save writes no elements")?;
    ensure!(at >= 2, "a save makes no elements");
    let (tree, write) = (save[at - 2], save[at]);
    // The factory allocates the root. Some versions immediately copy its 64 bytes
    // in four moves into a second allocation and lose the original pointer.
    let root_copy = save[..at].windows(2).find_map(|pair| {
        let (root, make) = pair[0];
        let (copy, alloc) = pair[1];
        if copy != root + 17 {
            return None;
        }
        let code = image.pe.derva_slice::<u8>(root + 5, 68).ok()?;
        // The size and null use r12 and r13 in either order. The latter
        // may be cleared after allocation, before the test of its result.
        let moves = match (&code[3..12], &code[20..23]) {
            (b"\x41\xbc\x40\0\0\0\x41\x8b\xcc", _) => &code[20..65],
            (b"\x41\xbd\x40\0\0\0\x41\x8b\xcd", b"\x45\x33\xe4") => &code[23..],
            _ => return None,
        };
        if &code[..3] != b"\x48\x8b\xd8"
            || &code[17..20] != b"\x48\x8b\xf0"
            || &moves[..37]
                != b"\x48\x85\xc0\x74\x20\
                \x0f\x10\x03\x0f\x11\x00\x0f\x10\x4b\x10\x0f\x11\x48\x10\
                \x0f\x10\x43\x20\x0f\x11\x40\x20\x0f\x10\x4b\x30\x0f\x11\x48\x30\
                \xeb\x03"
            || !matches!(
                &moves[37..],
                b"\x49\x8b\xf5\x48\x89\x74\x24\x30" | b"\x49\x8b\xf4\x48\x89\x74\x24\x38"
            )
        {
            return None;
        }
        let wrapper = image.pieces(make).ok()?;
        let jump = wrapper.get(1).filter(|i| i.mnemonic() == Mnemonic::Jmp)?;
        let maker = jump.near_branch_target() as u32;
        let (first, target) = *near(&image.whole(maker).ok()?).first()?;
        let size = image.pe.derva_slice::<u8>(first - 5, 5).ok()?;
        (target == alloc && size == b"\xb9\x40\0\0\0").then_some(copy - 3)
    });
    let drop = (save[at..].iter())
        .find(|c| calls(c.1).is_ok_and(|calls| calls.contains(&c.1)))
        .context("nothing deletes the elements")?
        .1;
    let parts = calls(write.1)?;
    let [linked, _, first, char, element, line, shared, close] = parts[..] else {
        bail!("the writer has {} parts", parts.len());
    };
    ensure!(
        first == open
            && line == char
            && calls(element)? == [open, char, element, char, shared, close],
        "an element is written by others than the root"
    );
    let code = image.pieces(element)?;
    let stream = (code.windows(3))
        .find(|w| {
            w[0].code() == Code::Mov_r64_rm64
                && w[0].op0_register() == Register::RCX
                && w[1..]
                    .iter()
                    .any(|i| i.near_branch_target() == u64::from(char))
        })
        .context("the writer has no stream")?[0]
        .memory_displacement32();
    // `child = make(..); if child { *(last ? last : &first) = child; last = child }`
    let root = *calls(tree.1)?.first().context("a tree without children")?;
    let roots = calls(root)?;
    // Both the root and the child maker can have a wrapper. In that case also
    // require the table to identify the same recursive call.
    let wrapped = || {
        let at = image.value("/luau/place_text/children").ok()?;
        for &children in &roots {
            for append in calls(children).ok()? {
                for make in calls(append).ok()? {
                    if near(&image.pieces(make).ok()?).contains(&(at, children)) {
                        return Some((children, append, make));
                    }
                }
            }
        }
        None
    };
    let (children, append, make) = roots
        .iter()
        .find(|&&f| calls(f).is_ok_and(|calls| calls.contains(&root)))
        .map(|&f| (root, f, f))
        .or_else(wrapped)
        .context("nothing makes a child")?;
    let mut list: Vec<u32> = (image.pieces(children)?.iter())
        .skip_while(|i| i.near_branch_target() != u64::from(append))
        .take(12)
        .filter(|i| i.code() == Code::Mov_rm64_r64 && i.op1_register() == Register::RAX)
        .filter(|i| i.op0_kind() == OpKind::Memory)
        .map(|i| i.memory_displacement32())
        .collect();
    list.sort_unstable();
    ensure!(list == [0, 8, 16], "elements hang together by {list:?}");
    let made = near(&image.pieces(make)?);
    let [at] = (made.iter().filter(|c| c.1 == children)).collect::<Vec<_>>()[..] else {
        bail!("an element gets its children more than once");
    };
    let archive = image.users("Failed to write archive")?;
    let check: Vec<u32> = (image.users("Content mismatch")?.into_iter())
        .filter(|f| !archive.contains(f))
        .collect();
    let [check] = check[..] else {
        bail!("{} functions check a text", check.len());
    };
    Ok(PlaceText {
        extra: false,
        root_copy,
        tree: tree.0,
        write: write.0,
        children: at.0,
        stream,
        open,
        element,
        shared,
        close,
        char: (char, prologue(image, char)?),
        drop,
        linked,
        check: (check, prologue(image, check)?),
    })
}

/// Calls can still match after the writer gains an argument. Check the stack
/// slots after the four register arguments, also when the table found the calls.
fn text_arguments(image: &Image, mut text: PlaceText) -> Result<PlaceText> {
    let ranges = image.pe.exception()?.image();
    let args = |call: u32| -> Result<_> {
        let range = ranges
            .get(ranges.partition_point(|f| f.EndAddress <= call))
            .context("no writer")?;
        let code = image.whole(range.BeginAddress)?;
        let at = code
            .iter()
            .position(|i| i.ip32() == call && i.is_call_near())
            .context("no writer call")?;
        let mut widths = [0; 5];
        for i in code[..at]
            .iter()
            .rev()
            .take_while(|i| i.mnemonic() != Mnemonic::Call)
        {
            let d = i.memory_displacement32();
            if i.op0_kind() == OpKind::Memory
                && i.memory_base() == Register::RSP
                && (32..72).contains(&d)
            {
                ensure!(
                    d % 8 == 0 && i.mnemonic() == Mnemonic::Mov,
                    "unusual argument"
                );
                widths[(d / 8 - 4) as usize] = i.memory_size().size();
            }
        }
        Ok(widths)
    };
    text.extra = match (args(text.tree)?, args(text.children)?) {
        ([8, 4, 0, 0, 0], [8, 8, 4, 0, 0]) => false,
        ([8, 4, 4, 0, 0], [8, 8, 4, 8, 0]) => true,
        _ => bail!("different arguments to the element builders"),
    };
    Ok(text)
}

fn hide_slot(code: &[Instruction]) -> Option<u32> {
    let at = code.windows(2).position(|w| {
        w[0].mnemonic() == Mnemonic::Call
            && w[0].op0_kind() == OpKind::Register
            && w[1].mnemonic() == Mnemonic::Test
            && w[1].op0_register() == Register::AL
    })?;
    let load = code[..at]
        .iter()
        .rfind(|i| i.mnemonic() == Mnemonic::Mov && i.op0_register() == code[at].op0_register())?;
    (load.op1_kind() == OpKind::Memory).then(|| load.memory_displacement64() as u32)
}

#[test]
fn instance_rule_uses_the_saved_method_not_the_descriptor_call() {
    // mov rdi,[rax+0xe0] / call [rax+0x48] / call rdi / test al,al
    let bytes = [
        0x48, 0x8b, 0xb8, 0xe0, 0, 0, 0, 0xff, 0x50, 0x48, 0xff, 0xd7, 0x84, 0xc0,
    ];
    let code: Vec<_> = Decoder::new(64, &bytes, DecoderOptions::NONE)
        .iter()
        .collect();
    assert_eq!(hide_slot(&code), Some(0xe0));
    assert_eq!(hide_slot(&code[1..]), None);
}

fn items(image: &Image, caller: u32) -> Result<Items> {
    let tested = |code: &[Instruction]| {
        let test =
            |i: &Instruction| i.mnemonic() == Mnemonic::Test && i.op0_register() == Register::RAX;
        code.windows(3)
            .rposition(|w| w[0].is_call_near() && (test(&w[1]) || test(&w[2])))
            .context("no tested call")
    };
    let mem = |i: &Instruction, m| i.mnemonic() == m && i.op0_kind() == OpKind::Memory;
    let code = image.whole(caller)?;
    let at = tested(&code)?;
    let maps = code[..at]
        .iter()
        .rfind(|i| i.is_ip_rel_memory_operand() && i.op0_register() == Register::RCX)
        .context("no factory maps")?
        .ip_rel_memory_address() as u32;
    // The lookup's caller is split in parts, the tested call in the last.
    let from = code[at].near_branch_target() as u32;
    let bytes = image.pe.derva_slice::<u8>(from, 0x200)?;
    let code: Vec<Instruction> = Decoder::with_ip(64, bytes, from.into(), DecoderOptions::NONE)
        .iter()
        .take_while(|i| i.mnemonic() != Mnemonic::Int3)
        .collect();
    let at = tested(&code)?;
    let slot = code[..at]
        .iter()
        .rfind(|i| mem(i, Mnemonic::Call))
        .context("no type call")?
        .memory_displacement64() as u32;
    let code = image.whole(code[at].near_branch_target() as u32)?;
    let copy = |from: Register| {
        code.iter()
            .find(|i| i.mnemonic() == Mnemonic::Mov && i.op1_register() == from)
            .map(|i| i.op0_register())
            .context("argument not kept")
    };
    let (this, ty) = (copy(Register::RCX)?, copy(Register::R8)?);
    let offsets = |f: &dyn Fn(&Instruction) -> bool, base: Register| -> Vec<u32> {
        let mut out: Vec<u32> = (code.iter())
            .filter(|i| f(i) && i.memory_base() == base)
            .map(|i| i.memory_displacement64() as u32)
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    };
    // Each map reads its mask, its buckets and, first in it, the end of its node list.
    let fields = offsets(&|i| i.op1_kind() == OpKind::Memory, this);
    let [a, _, _, b, _, _] = fields[..] else {
        bail!("factory map fields {fields:x?}");
    };
    let scalar = offsets(&|i| mem(i, Mnemonic::Cmp), ty);
    let id = offsets(&|i| i.mnemonic() == Mnemonic::Movzx, ty);
    let types: Vec<u32> = code
        .windows(2)
        .filter(|w| w[0].is_call_near() && w[1].mnemonic() == Mnemonic::Cmp)
        .map(|w| w[0].near_branch_target() as u32)
        .collect();
    // The tree asks for a row and skips it when the lookup returns null.
    let add_row = || {
        let [add] = image.callers(caller).ok()?[..] else {
            return None;
        };
        let code = image.whole(add).ok()?;
        let w = code.windows(4).find(|w| {
            w[0].is_call_near()
                && w[0].len() == 5
                && w[0].near_branch_target() == u64::from(caller)
                && w[1].mnemonic() == Mnemonic::Mov
                && w[1].op1_register() == Register::RAX
                && w[2].mnemonic() == Mnemonic::Test
                && w[2].op0_register() == Register::RAX
                && w[2].op1_register() == Register::RAX
                && w[3].mnemonic() == Mnemonic::Je
        })?;
        Some(w[0].ip32())
    };
    Ok(Items {
        add_row: add_row(),
        maps,
        lists: [a, b],
        slot,
        id: *id.first().context("no type id")?,
        scalar: scalar[..].try_into().context("scalar flags")?,
        types: types[..].try_into().context("own types")?,
    })
}

/// What the bridge reads of Studio's own Qt widgets.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Widgets {
    /// Offset of RbxQt::DEPRECATED_PopupMessageBox's icon kind (1 warning, 2 alert).
    #[serde(default)]
    pub popup_icon: u32,
    /// RVA of the host's StandardButton -> button text, its copy of
    /// QPlatformTheme::defaultStandardButtonText, which labels that box's own push buttons.
    #[serde(default)]
    pub button_text: u32,
    /// Studio's service map, lookup, container getter, INameValueStoreManager key and vftable.
    #[serde(default)]
    pub name_store: Option<[u32; 5]>,
    #[serde(default)]
    pub rules: Vec<String>,
}

struct Reg<'a> {
    /// RVA of the first entry.
    rva: u32,
    entries: Vec<(&'a str, u32)>,
}

/// FNV-1a.
fn hash(text: &[u8]) -> u32 {
    (text.iter()).fold(0x811c9dc5, |h, &b| {
        (h ^ u32::from(b)).wrapping_mul(0x01000193)
    })
}

struct Image<'a> {
    pe: PeFile<'a>,
    base: u64,
    text: Vec<(u32, u32)>,
    data_sections: Vec<(u32, &'a [u8], bool)>,
    arrays: Vec<Reg<'a>>,
    /// Every text of the data, a hash of it above its address, in order.
    texts: Vec<u64>,
    /// Target RVA above instruction RVA for each candidate, in order.
    refs: OnceLock<Vec<u64>>,
    /// What the read-only data points to: the target's RVA above that of the slot, in order.
    pointers: OnceLock<Vec<u64>>,
    /// The complete object locators of each RTTI type descriptor: offset and RVA.
    locators: OnceLock<FxHashMap<u32, Vec<(u32, u32)>>>,
    known: known::Known,
    /// The functions that the rules looked into, while `known.bin` is made.
    seen: OnceLock<std::sync::Mutex<HashSet<u32>>>,
}

impl<'a> Image<'a> {
    fn new(pe: PeFile<'a>) -> Result<Self> {
        let base = pe.optional_header().ImageBase;
        let text: Vec<(u32, u32)> = pe
            .section_headers()
            .iter()
            .filter(|s| s.Characteristics & IMAGE_SCN_MEM_EXECUTE != 0)
            .map(|s| (s.VirtualAddress, s.VirtualAddress + s.VirtualSize))
            .collect();
        let mut data_sections = Vec::new();
        for s in pe.section_headers().iter().filter(|s| {
            s.Characteristics & IMAGE_SCN_CNT_INITIALIZED_DATA != 0
                && s.Characteristics & IMAGE_SCN_MEM_EXECUTE == 0
                && s.SizeOfRawData != 0
        }) {
            let len = s.SizeOfRawData.min(s.VirtualSize) as usize;
            let slice = pe.derva_slice::<u8>(s.VirtualAddress, len)?;
            let writable = s.Characteristics & IMAGE_SCN_MEM_WRITE != 0;
            data_sections.push((s.VirtualAddress, slice, writable));
        }
        let mut image = Self {
            pe,
            base,
            text,
            data_sections,
            arrays: Vec::new(),
            texts: Vec::new(),
            refs: OnceLock::new(),
            pointers: OnceLock::new(),
            locators: OnceLock::new(),
            known: known::Known::default(),
            seen: OnceLock::new(),
        };
        (image.arrays, image.texts) = image.scan_data();
        Ok(image)
    }

    fn is_code(&self, rva: u32) -> bool {
        self.text.iter().any(|&(lo, hi)| (lo..hi).contains(&rva))
    }

    /// A short printable identifier, as library function names are.
    fn name(&self, rva: u32) -> Option<&'a str> {
        if self.is_code(rva) {
            return None;
        }
        let s = if let Some(bytes) = self.data_sections.iter().find_map(|&(base, data, _)| {
            let off = rva.checked_sub(base)? as usize;
            (off < data.len()).then(|| &data[off..])
        }) {
            let max = bytes.len().min(33);
            let len = bytes[..max].iter().position(|&b| b == 0)?;
            if len == 0 || !bytes[..len].iter().all(|b| b.is_ascii_graphic()) {
                return None;
            }
            return std::str::from_utf8(&bytes[..len]).ok();
        } else {
            self.pe.derva_c_str(rva).ok()?.to_str().ok()?
        };
        (!s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_graphic())).then_some(s)
    }

    fn entry(&self, data: &[u8], at: usize) -> Option<(&'a str, u32)> {
        let func = u64::from_le_bytes(data.get(at + 8..at + 16)?.try_into().ok()?);
        let func = u32::try_from(func.checked_sub(self.base)?).ok()?;
        if !self.is_code(func) {
            return None;
        }
        let name = u64::from_le_bytes(data.get(at..at + 8)?.try_into().ok()?);
        let name = u32::try_from(name.checked_sub(self.base)?).ok()?;
        Some((self.name(name)?, func))
    }

    /// Single parallel scan of initialized data for both `luaL_Reg` arrays and texts.
    fn scan_data(&self) -> (Vec<Reg<'a>>, Vec<u64>) {
        let mut jobs = Vec::new();
        for (sec_idx, &(sec_rva, data, _)) in self.data_sections.iter().enumerate() {
            let mut start = 0;
            while start < data.len() {
                let end = (start + DATA_CHUNK).min(data.len());
                jobs.push((sec_idx, sec_rva, data, start, end));
                start = end;
            }
        }
        let parts: Vec<(Vec<Reg<'a>>, Vec<u64>)> = jobs
            .into_par_iter()
            .map(|(_, sec_rva, data, start, end)| {
                let mut arrays = Vec::new();
                let mut at = if start == 0 {
                    0
                } else {
                    let mut back = start;
                    while back >= 16
                        && (self.entry(data, back - 16).is_some()
                            || self.entry(data, back - 8).is_some())
                    {
                        back -= 8;
                    }
                    back
                };
                while at < end && at + 16 <= data.len() {
                    let Some(first) = self.entry(data, at) else {
                        at += 8;
                        continue;
                    };
                    let mut entries = vec![first];
                    let mut next = at + 16;
                    while let Some(e) = self.entry(data, next) {
                        entries.push(e);
                        next += 16;
                    }
                    if at >= start {
                        let terminated = data
                            .get(next..next + 16)
                            .is_some_and(|t| t.iter().all(|&b| b == 0));
                        if terminated && entries.len() >= 2 {
                            arrays.push(Reg {
                                rva: sec_rva + at as u32,
                                entries,
                            });
                        }
                    }
                    at = next;
                }
                let mut texts = Vec::new();
                let mut at = start;
                while at < end {
                    let text = &data[at..];
                    let text = &text[..text.iter().position(|&b| b == 0).unwrap_or(text.len())];
                    let begins = at == 0 || data[at - 1] == 0;
                    if begins
                        && text.len() >= 4
                        && text[..4].iter().all(|b| matches!(b, b' '..=b'~'))
                    {
                        texts.push(u64::from(hash(text)) << 32 | u64::from(sec_rva + at as u32));
                    }
                    at += text.len() + 1;
                }
                (arrays, texts)
            })
            .collect();
        let (arrays, texts): (Vec<_>, Vec<_>) = parts.into_iter().unzip();
        let mut texts = texts.concat();
        texts.par_sort_unstable();
        (arrays.into_iter().flatten().collect(), texts)
    }

    /// Where the image has exactly this text, the first time. A finder names what it looks for here:
    /// there is no list of the texts, so nobody else's can take its place.
    fn text(&self, text: &str) -> Result<u32> {
        let hash = hash(text.as_bytes());
        let from = self.texts.partition_point(|&t| t >> 32 < u64::from(hash));
        (self.texts[from..].iter())
            .take_while(|&&t| t >> 32 == u64::from(hash))
            .map(|&t| t as u32)
            .find(|&at| (self.pe.derva_c_str(at)).is_ok_and(|s| s.as_ref() == text.as_bytes()))
            .with_context(|| format!("the text {text:?} is not in the image"))
    }

    /// Studio also copies string literals directly into a string, 16 bytes at a time.
    fn users(&self, text: &str) -> Result<Vec<u32>> {
        Ok(self
            .scan_for(&[self.text(text)?], Mnemonic::Lea, true)?
            .remove(0))
    }

    fn users_of(&self, address: u32) -> Result<Vec<u32>> {
        Ok(self.referencing(&[address])?.remove(0))
    }

    /// The one function that loads the address of a text.
    fn user(&self, text: &str) -> Result<u32> {
        let users = self.users(text)?;
        let [user] = users[..] else {
            bail!("{} functions have the text {text:?}", users.len());
        };
        Ok(user)
    }

    fn range(&self, text: &str) -> Result<[u32; 2]> {
        let start = self.user(text)?;
        let end = self.whole(start)?.last().context("no code")?.next_ip() as u32;
        Ok([start, end])
    }

    /// The vftable of the class with this RTTI name. Its type descriptor begins 16 bytes before that.
    fn class(&self, name: &str) -> Result<u32> {
        self.vftable(self.text(name)? - 16)
    }

    fn method(&self, table: u32, slot: u32) -> Result<u32> {
        self.pointer(table + slot * 8)
            .filter(|&at| self.is_code(at))
            .with_context(|| format!("no code at vtable slot {slot}"))
    }

    /// The arrays holding every name in `names`.
    fn holding(&self, names: &[&str]) -> impl Iterator<Item = &Reg<'a>> {
        (self.arrays.iter()).filter(|r| names.iter().all(|n| r.entries.iter().any(|(e, _)| e == n)))
    }

    /// The one array holding every name in `names`.
    fn array(&self, names: &[&str]) -> Result<&Reg<'a>> {
        let mut found = self.holding(names);
        let first = found
            .next()
            .with_context(|| format!("no luaL_Reg array holds {names:?}"))?;
        ensure!(
            found.next().is_none(),
            "several luaL_Reg arrays hold {names:?}"
        );
        Ok(first)
    }

    /// The function called `entry` there. Luau has some libraries twice, the newer one behind a
    /// switch; what both share is the same function.
    fn function(&self, names: &[&str], entry: &str) -> Result<u32> {
        let mut found = (self.holding(names))
            .filter_map(|r| r.entries.iter().find(|(n, _)| *n == entry))
            .map(|e| e.1);
        let first = found
            .next()
            .with_context(|| format!("no luaL_Reg array holds {names:?} and {entry}"))?;
        ensure!(
            found.all(|f| f == first),
            "several functions called {entry} beside {names:?}"
        );
        Ok(first)
    }

    /// Instructions of the function at `rva`: its unwind range, or up to the first `int3`
    fn decode(&self, rva: u32) -> Result<Vec<Instruction>> {
        let mut out = self.whole(rva)?;
        if let Some(i) = out.iter().position(|i| i.mnemonic() == Mnemonic::Int3) {
            out.truncate(i + 1);
        }
        Ok(out)
    }

    /// Every instruction of the function's unwind range, past the `int3` after no-return calls. A
    /// function without one calls nothing and ends at its padding.
    fn whole(&self, rva: u32) -> Result<Vec<Instruction>> {
        if let Some(seen) = self.seen.get() {
            seen.lock().unwrap().insert(rva);
        }
        let end = self.pe.exception().ok().and_then(|e| {
            let table = e.image();
            let i = table.binary_search_by_key(&rva, |f| f.BeginAddress).ok()?;
            Some(table[i].EndAddress)
        });
        let Some(end) = end else {
            return self.pieces(rva);
        };
        let code = self.pe.derva_slice::<u8>(rva, (end - rva) as usize)?;
        Ok(Decoder::with_ip(64, code, rva.into(), DecoderOptions::NONE)
            .iter()
            .collect())
    }

    /// The function up to its padding; compilers cut the unwind range of many into pieces.
    fn pieces(&self, rva: u32) -> Result<Vec<Instruction>> {
        self.pieces_in(rva, 0x400)
    }

    fn pieces_in(&self, rva: u32, bytes: usize) -> Result<Vec<Instruction>> {
        let code = self.pe.derva_slice::<u8>(rva, bytes)?;
        Ok(Decoder::with_ip(64, code, rva.into(), DecoderOptions::NONE)
            .iter()
            .take_while(|i| i.mnemonic() != Mnemonic::Int3)
            .collect())
    }

    /// Direct call targets in instruction order.
    fn calls(&self, rva: u32) -> Result<Vec<u32>> {
        Ok(self
            .decode(rva)?
            .iter()
            .filter(|i| i.mnemonic() == Mnemonic::Call && i.op0_kind() == OpKind::NearBranch64)
            .map(|i| i.near_branch_target() as u32)
            .collect())
    }

    /// Where a function calls another.
    fn calls_of(&self, rva: u32, target: u32) -> Result<Vec<u32>> {
        Ok((self.decode(rva)?.iter())
            .filter(|i| i.is_call_near() && i.near_branch_target() as u32 == target)
            .map(|i| i.ip() as u32)
            .collect())
    }

    fn only_call(&self, from: u32, to: u32) -> Result<u32> {
        let [at] = self.calls_of(from, to)?[..] else {
            bail!("expected one call from {from:#x} to {to:#x}");
        };
        Ok(at)
    }

    fn nth_call(&self, rva: u32, n: usize) -> Result<u32> {
        self.calls(rva)?
            .get(n)
            .copied()
            .with_context(|| format!("function {rva:#x} has no call #{n}"))
    }

    /// The code address `rva` loads into `reg` with a RIP-relative `lea`.
    fn lea_into(&self, rva: u32, reg: Register) -> Result<u32> {
        self.decode(rva)?
            .iter()
            .filter(|i| i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand())
            .filter(|i| i.op0_register() == reg)
            .map(|i| i.ip_rel_memory_address() as u32)
            .find(|&t| self.is_code(t))
            .with_context(|| format!("function {rva:#x} loads no code address into {reg:?}"))
    }
    fn tail_jump(&self, rva: u32) -> Result<u32> {
        self.decode(rva)?
            .iter()
            .find(|i| i.mnemonic() == Mnemonic::Jmp && i.op0_kind() == OpKind::NearBranch64)
            .map(|i| i.near_branch_target() as u32)
            .with_context(|| format!("function {rva:#x} has no tail jump"))
    }

    /// For each target, the functions holding a `lea r64, [rip+target]`, in RVA order.
    fn referencing(&self, targets: &[u32]) -> Result<Vec<Vec<u32>>> {
        self.scan(targets, Mnemonic::Lea)
    }

    fn callers(&self, target: u32) -> Result<Vec<u32>> {
        Ok(self.scan(&[target], Mnemonic::Call)?.remove(0))
    }

    /// The same for functions whose unwind range is in parts.
    fn calling(&self, target: u32) -> Result<Vec<u32>> {
        let table = self.pe.exception()?.image();
        let mut out: Vec<_> = (self.callers(target)?.into_iter())
            .filter_map(|f| table.binary_search_by_key(&f, |r| r.BeginAddress).ok())
            .map(|i| crate::pe::function_entry(self.pe, &table[i]))
            .collect();
        out.dedup();
        Ok(out)
    }

    fn scan(&self, targets: &[u32], kind: Mnemonic) -> Result<Vec<Vec<u32>>> {
        self.scan_for(targets, kind, false)
    }

    /// Decode only the candidates for each target, in instruction order.
    fn scan_for(&self, targets: &[u32], kind: Mnemonic, text: bool) -> Result<Vec<Vec<u32>>> {
        let lea = kind == Mnemonic::Lea;
        let refs = self.refs.get_or_init(|| self.scan_refs());
        let table = self.pe.exception()?.image();
        let mut out = vec![Vec::new(); targets.len()];
        for (k, &target) in targets.iter().enumerate() {
            // A branch belongs to the first occurrence of its target.
            if !lea && targets[..k].contains(&target) {
                continue;
            }
            let from = refs.partition_point(|&r| r >> 32 < u64::from(target));
            let users = &mut out[k];
            for &r in (refs[from..].iter()).take_while(|&&r| r >> 32 == u64::from(target)) {
                let ip = r as u32;
                let Ok(code) = self.pe.derva_slice::<u8>(ip, if lea { 7 } else { 5 }) else {
                    continue;
                };
                let ins = Decoder::with_ip(64, code, ip.into(), DecoderOptions::NONE).decode();
                if ins.mnemonic() != kind
                    && !(text && matches!(ins.mnemonic(), Mnemonic::Movups | Mnemonic::Movaps))
                {
                    continue;
                }
                let to = if lea {
                    ins.ip_rel_memory_address()
                } else {
                    ins.near_branch_target()
                };
                if to != u64::from(target) {
                    continue;
                }
                // A thunk is all jump and has no unwind entry.
                if kind == Mnemonic::Jmp {
                    users.push(ip);
                    continue;
                }
                let i = table.partition_point(|f| f.EndAddress <= ip);
                if let Some(f) = table.get(i).filter(|f| f.BeginAddress <= ip)
                    && users.last() != Some(&f.BeginAddress)
                {
                    users.push(f.BeginAddress);
                }
            }
        }
        Ok(out)
    }

    /// One pass over the code for RIP-relative LEAs, vector loads and direct branches.
    fn scan_refs(&self) -> Vec<u64> {
        let mut jobs = Vec::new();
        for &(lo, hi) in &self.text {
            let Ok(code) = self.pe.derva_slice::<u8>(lo, (hi - lo) as usize) else {
                continue;
            };
            let limit = code.len().saturating_sub(4);
            jobs.extend(
                (0..limit)
                    .step_by(CODE_CHUNK)
                    .map(|start| (lo, code, start, limit)),
            );
        }
        let parts: Vec<Vec<u64>> = jobs
            .into_par_iter()
            .map(|(lo, code, start, limit)| {
                let end = (start + CODE_CHUNK).min(limit);
                let mut refs = Vec::new();
                for at in start..end {
                    let len = match &code[at..] {
                        [0xe8 | 0xe9, ..] => 5,
                        [0x48 | 0x4c, 0x8d, m, _, _, _, _, ..]
                        | [0x0f, 0x10 | 0x28, m, _, _, _, _, ..]
                            if m & 0xc7 == 5 =>
                        {
                            7
                        }
                        _ => continue,
                    };
                    let next = at + len;
                    let disp = i32::from_le_bytes(code[next - 4..next].try_into().unwrap());
                    let to = (lo + next as u32).wrapping_add_signed(disp);
                    refs.push(u64::from(to) << 32 | u64::from(lo + at as u32));
                }
                refs
            })
            .collect();
        // Free each chunk as we go. concat() holds two full copies at the peak.
        let mut refs = Vec::with_capacity(parts.iter().map(Vec::len).sum());
        for part in parts {
            refs.extend(part);
        }
        refs.par_sort_unstable();
        refs
    }

    /// RVA of the import address table slot for `dll!symbol`.
    fn import_slot(&self, dll: &str, symbol: &str) -> Result<u32> {
        for desc in self.pe.imports()? {
            if !desc.dll_name()?.to_str()?.eq_ignore_ascii_case(dll) {
                continue;
            }
            let first = desc.image().FirstThunk;
            for (i, import) in desc.int()?.enumerate() {
                if let pelite::pe64::imports::Import::ByName { name, .. } = import?
                    && name.to_str()? == symbol
                {
                    return Ok(first + 8 * i as u32);
                }
            }
        }
        bail!("{dll}!{symbol} is not imported")
    }

    /// Functions storing a byte register to `[base+disp]`, `88 /r` with a 32-bit displacement
    /// and no index. One parallel byte scan of the code; each hit is confirmed by decoding it.
    fn byte_stores(&self, disp: u32) -> Result<Vec<u32>> {
        let table = self.pe.exception()?.image();
        let needle = disp.to_le_bytes();
        let mut jobs = Vec::new();
        for &(lo, hi) in &self.text {
            let Ok(code) = self.pe.derva_slice::<u8>(lo, (hi - lo) as usize) else {
                continue;
            };
            let limit = code.len().saturating_sub(5);
            let mut start = 1;
            while start < limit {
                let end = (start + CODE_CHUNK).min(limit);
                jobs.push((lo, code, start, end));
                start = end;
            }
        }
        let parts: Vec<Vec<u32>> = jobs
            .into_par_iter()
            .map(|(lo, code, start, end)| {
                let mut hits = Vec::new();
                for at in start..end {
                    if code[at] != 0x88 || code[at + 1] >> 6 != 2 {
                        continue;
                    }
                    let d = at + 2 + usize::from(code[at + 1] & 7 == 4);
                    if code.get(d..d + 4) != Some(needle.as_slice()) {
                        continue;
                    }
                    let ins_start = at - usize::from(code[at - 1] & 0xf0 == 0x40);
                    let ip = lo + ins_start as u32;
                    let ins = Decoder::with_ip(
                        64,
                        &code[ins_start..d + 4],
                        ip.into(),
                        DecoderOptions::NONE,
                    )
                    .decode();
                    if ins.code() != Code::Mov_rm8_r8
                        || ins.memory_index() != Register::None
                        || ins.memory_displacement64() != u64::from(disp)
                    {
                        continue;
                    }
                    let i = table.partition_point(|f| f.EndAddress <= ip);
                    if let Some(f) = table.get(i).filter(|f| f.BeginAddress <= ip) {
                        hits.push(f.BeginAddress);
                    }
                }
                hits
            })
            .collect();
        let mut out = Vec::new();
        for part in parts {
            for func in part {
                if !out.contains(&func) {
                    out.push(func);
                }
            }
        }
        Ok(out)
    }

    /// See `Render::stm_stack_lists`. What makes a stack first asks for an unused one: the group is
    /// the processor's, the list the size's power of two, and the first 48 bits of its head lead to the
    /// stack.
    fn stm_stack_lists(&self, maker: u32) -> Result<([u32; 2], [u32; 2])> {
        let take = *self.calls(maker)?.first().context("it calls nothing")?;
        let code = self.whole(take)?;
        let start = &code[..code.len().min(48)];
        ensure!(
            start
                .iter()
                .any(|i| i.op1_kind() == OpKind::Memory && i.memory_displacement64() == 8),
            "{take:#x} doesn't take the groups from the pool"
        );
        let numbers: Vec<u64> = start
            .iter()
            .filter(|i| {
                use Mnemonic::*;
                matches!(i.mnemonic(), Mov | And | Imul | Add)
            })
            .filter_map(|i| i.try_immediate(i.op_count() - 1).ok())
            .collect();
        match numbers[..] {
            [
                0xffff_0000_0000_0000,
                0xffff_ffff_ffff,
                0x7c4_acdd,
                15,
                apart,
                first,
                ..,
            ] => Ok((
                [apart as u32, first as u32],
                [take, prologue(self, take)?.into()],
            )),
            _ => bail!("{take:#x} takes them another way: {numbers:x?}"),
        }
    }

    fn stm_stack_alloc(&self) -> Result<(u32, u8)> {
        let vp_slot = self.import_slot("kernel32.dll", "VirtualProtect")?;
        let table = self.pe.exception()?.image();
        let mut funcs: Vec<u32> = self
            .text
            .iter()
            .filter_map(|&(lo, hi)| {
                Some((lo, self.pe.derva_slice::<u8>(lo, (hi - lo) as usize).ok()?))
            })
            .flat_map(|(lo, code)| {
                let limit = code.len().saturating_sub(5);
                (0..limit)
                    .step_by(CODE_CHUNK)
                    .map(move |s| (lo, code, s, (s + CODE_CHUNK).min(limit)))
            })
            .collect::<Vec<_>>()
            .into_par_iter()
            .flat_map(|(lo, code, start, end)| {
                let mut hits = Vec::new();
                for at in start..end {
                    if code[at] == 0xff && code[at + 1] == 0x15 {
                        let ip = lo + at as u32;
                        let disp = i32::from_le_bytes(code[at + 2..at + 6].try_into().unwrap());
                        if (ip + 6).wrapping_add_signed(disp) == vp_slot {
                            let i = table.partition_point(|f| f.EndAddress <= ip);
                            if let Some(f) = table.get(i).filter(|f| f.BeginAddress <= ip) {
                                hits.push(f.BeginAddress);
                            }
                        }
                    }
                }
                hits
            })
            .collect();
        funcs.sort_unstable();
        funcs.dedup();
        let mut found = Vec::new();
        for func in funcs {
            let code = self.decode(func)?;
            if code.windows(5).any(|w| {
                let c = w[4];
                c.mnemonic() == Mnemonic::Call
                    && c.is_ip_rel_memory_operand()
                    && c.ip_rel_memory_address() == u64::from(vp_slot)
                    && w[..4].iter().any(|i| {
                        i.mnemonic() == Mnemonic::Mov
                            && i.op0_register() == Register::R8D
                            && i.op1_kind() == OpKind::Immediate32
                            && i.immediate32() == 0x104
                    })
            }) {
                let mut len = 0usize;
                for ins in &code {
                    if ins.is_ip_rel_memory_operand() || ins.flow_control() != FlowControl::Next {
                        break;
                    }
                    len += ins.len();
                    if len >= 14 {
                        break;
                    }
                }
                ensure!(
                    (14..=32).contains(&len),
                    "stm_stack_alloc {func:#x} prologue {len}B"
                );
                found.push((func, len as u8));
            }
        }
        ensure!(
            found.len() == 1,
            "{} VirtualProtect(PAGE_GUARD) functions",
            found.len()
        );
        Ok(found[0])
    }

    /// Read-only initialized data slots holding `ImageBase + rva` for each candidate in `rvas`.
    fn ro_pointer_slots_many(&self, rvas: &[u32]) -> Vec<Vec<u32>> {
        let pointers = self.pointers.get_or_init(|| self.scan_pointers());
        let slots = |&rva: &u32| {
            let from = pointers.partition_point(|&p| p >> 32 < u64::from(rva));
            (pointers[from..].iter())
                .take_while(|&&p| p >> 32 == u64::from(rva))
                .map(|&p| p as u32)
                .collect()
        };
        rvas.iter().map(slots).collect()
    }

    /// One pass over the read-only data for all that points into the image.
    fn scan_pointers(&self) -> Vec<u64> {
        let size = u64::from(self.pe.optional_header().SizeOfImage);
        let mut jobs = Vec::new();
        for &(rva, data, _) in self.data_sections.iter().filter(|s| !s.2) {
            let chunks = data[..data.len() & !7].chunks(DATA_CHUNK).enumerate();
            jobs.extend(chunks.map(|(i, chunk)| (rva + (i * DATA_CHUNK) as u32, chunk)));
        }
        let parts: Vec<Vec<u64>> = (jobs.into_par_iter())
            .map(|(rva, chunk)| {
                let words = chunk.as_chunks::<8>().0.iter().enumerate();
                words
                    .filter_map(|(i, word)| {
                        let to = u64::from_le_bytes(*word).checked_sub(self.base)?;
                        (to < size).then_some(to << 32 | u64::from(rva + 8 * i as u32))
                    })
                    .collect()
            })
            .collect();
        let mut pointers = parts.concat();
        pointers.par_sort_unstable();
        pointers
    }

    /// The vftable whose complete object locator names RTTI type descriptor `td` at offset 0.
    fn vftable(&self, td: u32) -> Result<u32> {
        let found = self.vftables(td)?;
        let mut whole = found.iter().filter(|v| v.0 == 0);
        let (Some(&(_, vftable)), None) = (whole.next(), whole.next()) else {
            bail!("{} vftables of type {td:#x}: {found:x?}", found.len());
        };
        Ok(vftable)
    }

    /// The vftables whose complete object locators name RTTI type descriptor `td`, by offset.
    fn vftables(&self, td: u32) -> Result<Vec<(u32, u32)>> {
        let locators = self.locators.get_or_init(|| self.scan_locators());
        let found = locators.get(&td).map_or(&[][..], |l| l);
        let locators: Vec<_> = found.iter().map(|f| f.1).collect();
        let slots = self.ro_pointer_slots_many(&locators);
        Ok((found.iter().zip(slots))
            .flat_map(|(f, slots)| slots.into_iter().map(|slot| (f.0, slot + 8)))
            .collect())
    }

    fn scan_locators(&self) -> FxHashMap<u32, Vec<(u32, u32)>> {
        let mut found = FxHashMap::<_, Vec<_>>::default();
        for &(rva, data, _) in self.data_sections.iter().filter(|s| !s.2) {
            // signature 1, offset, constructor displacement, type, class, the locator itself
            for (i, word) in data.as_chunks::<4>().0.windows(6).enumerate() {
                let [signature, offset, _, of, _, this] =
                    std::array::from_fn(|i| u32::from_le_bytes(word[i]));
                let at = rva + 4 * i as u32;
                if signature == 1 && this == at {
                    found.entry(of).or_default().push((offset, at));
                }
            }
        }
        found
    }
}

const BASE: &[&str] = &["assert", "gcinfo", "rawlen", "typeof", "select", "rawequal"];
const TABLE: &[&str] = &["foreachi", "getn", "freeze", "pack"];
const COROUTINE: &[&str] = &["create", "wrap", "isyieldable"];
const MATH: &[&str] = &["abs", "clamp", "noise"];
/// Engine globals registered next to the Luau libraries.
const ENGINE: &[&str] = &["require", "printidentity", "PluginManager", "settings"];

fn library(names: &[&str]) -> &'static str {
    match names[0] {
        "assert" => "base",
        "foreachi" => "table",
        "create" => "coroutine",
        "abs" => "math",
        _ => "engine",
    }
}

struct Derivation<'a> {
    image: &'a Image<'a>,
    api: BTreeMap<String, u32>,
    rules: Vec<String>,
}

impl Derivation<'_> {
    /// Record `name`. It is 0, so still to be found, without a rule or when two disagree.
    fn put(&mut self, name: &str, rva: u32, rule: String) {
        let prior = self.api.entry(name.into()).or_default();
        if *prior == 0 {
            *prior = rva;
        } else if rva != 0 && *prior != rva {
            eprintln!(
                "renium-prep: {name}: {rule} gives {rva:#x}, an earlier rule gave {prior:#x}"
            );
            *prior = 0;
        }
        self.rules.push(format!("{name} = {rule} -> {rva:#x}"));
    }

    /// Record the calls at the given positions of `f`, which is `what`.
    fn calls_of(&mut self, what: &str, f: Result<u32>, names: &[(usize, &str)]) {
        let calls = without(what, f.and_then(|f| self.image.calls(f))).unwrap_or_default();
        for &(n, name) in names {
            let target = calls.get(n).copied().unwrap_or(0);
            self.put(name, target, format!("{what} call #{n}"));
        }
    }

    fn calls(&mut self, lib: &[&str], entry: &str, names: &[(usize, &str)]) {
        let f = self.image.function(lib, entry);
        self.calls_of(&format!("{}.{entry}", library(lib)), f, names);
    }
}

/// RenderView's methods that the bridge names, in the order of its headless.rs.
#[expect(
    dead_code,
    reason = "not every one is named here, but each has its place"
)]
#[derive(Clone, Copy, Debug)]
enum View {
    Another,
    AddWindow,
    RemoveWindow,
    Bind,
    Prepare,
    Perform,
    SetViewport,
    Shown,
    Device,
    NoDevice,
    Clear,
    Settled,
    Workspace,
    Stats,
    DataModel,
    TakeLost,
    Destroy,
    Emulated,
    IsEmulated,
    Headset,
    Count,
}

/// What the bridge needs to run the engine without a renderer (see docs/HEADLESS.md). All zero
/// when the release does not match, which leaves only the headless mode unavailable.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Headless {
    /// The numbers of RenderView's methods in the order of `View`, and how many it has. The bridge
    /// has a stand-in for the view with the same methods.
    #[serde(default)]
    pub view: [u32; View::Count as usize + 1],
    /// `RenderView* create(window)`, and its position-independent prologue length.
    pub create_view: u32,
    pub create_view_prologue: u8,
    /// `DataModelRenderer(this, context, window, DataModel, fallback)`, likewise. The context
    /// starts with the view and holds the `RenderThrottleModel` at 0x28.
    pub renderer: u32,
    pub renderer_prologue: u8,
    /// DataModelRenderer::drawPluginGuis(renderer, DataModel).
    #[serde(default)]
    pub panels: u32,
    /// Dock manager's pass over panels belonging to the other DataModel.
    #[serde(default)]
    pub dock_layout: (u32, u8),
    /// What sets `VRService.VREnabled` by the headset on the computer, for each place on view.
    #[serde(default)]
    pub worn_headset: u32,
    /// `pose(VRService, part, &CFrame, 0)`: where the head (0) or a hand (1, 2) is.
    #[serde(default)]
    pub pose: u32,
    /// `find(DataModel + container_of)` is the `VRService`, and `reset(VRService)` puts the head, the hands
    /// and the floor at the origin.
    #[serde(default)]
    pub unworn: [u32; 2],
    /// Studio's get-or-create functions for services installed by the view.
    #[serde(default)]
    pub view_services: [u32; 6],
    /// Also created by the view. Separate so older manifests still load.
    #[serde(default)]
    pub lod_data: u32,
    /// Studio's plugin start, its prologue, DataModel kind and Lighting getter.
    #[serde(default)]
    pub lighting: [u32; 4],
    /// VideoScreenCaptureService's request, graphics query, future, source and signal function.
    #[serde(default)]
    pub video: [u32; 5],
    /// `make(mode, window, settings)` allocates a view for `create_view` and calls
    /// `construct(view, mode, window, settings)`.
    pub make: u32,
    pub make_prologue: u8,
    pub construct: u32,
    /// Studio's end after an error of the graphics device: `device_error(this, DeviceError)`.
    pub device_error: u32,
    pub device_error_prologue: u8,
    /// DeviceD3D11's deleting destructor slot and its first unreleased adapter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unreleased_adapters: Option<[u32; 2]>,
    /// Conversions of the zero time passed to the two allocation counters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allocation_time: Option<[u32; 2]>,
    /// Studio ends itself with this call when it gets no texture for a character's looks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub looks_refused: Option<u32>,
    /// Holds `bind_refused(this, error)`, which tells in a box that a view did not take its world.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bind_refused: Option<u32>,
    /// Holds the job `take_out(&object)`, which a view posts to the place it leaves.
    pub take_out: u32,
    /// `workspace(DataModel + workspace_of)`; its camera is virtual 1 of the interface at
    /// `camera_of`.
    pub workspace: u32,
    pub workspace_of: u32,
    pub camera_of: u32,
    /// `look(room, world, eye, around)`: one of the rays with which the engine finds the room around
    /// the camera, for its reflections. The room has a state, 1 while one is on its way, and at
    /// `room_step` how many there were. 0 for none.
    pub room: u32,
    pub room_prologue: u8,
    pub room_step: u32,
    /// What `renderPrepare` writes for scripts, in its order: `Camera::setViewport(int16[2])`, the
    /// UI root's rectangle, `insets(camera + camera_base, gui + insets_of)`, the near plane.
    /// `gui(DataModel + container_of)` finds the UI root service.
    pub container_of: u32,
    pub camera_viewport: u32,
    pub gui: u32,
    pub gui_rect: u32,
    pub insets: u32,
    pub insets_of: u32,
    pub camera_base: u32,
    pub camera_near: u32,
    /// Bits of the near plane's `f32`.
    pub near: u32,
    /// `RenderView::setViewport` hands the size to `screen_size(screen(DataModel + container_of), w, h)`.
    pub screen: u32,
    pub screen_size: u32,
    /// `can_write(DataModel)`: this thread may change it now.
    #[serde(default)]
    pub can_write: u32,
    /// `borrow(DataModel) -> lender` and `give_back(DataModel, lender)`: the right to change it, from
    /// the thread that has it and waits.
    #[serde(default)]
    pub borrow: [u32; 2],
    /// `shown(DataModel, bool)`: the renderer took the DataModel or let go of it.
    pub shown: u32,
    /// The byte of the switch `DebugContentProviderSkipPreloadFromTextureManager`.
    pub skip_textures: u32,
    /// The end of an asset preload, its prologue and the name of the Image asset type.
    #[serde(default)]
    pub preload: [u32; 3],
    /// What takes the result of an asset's plain download, its prologue, and what prints why one failed.
    #[serde(default)]
    pub preload_failed: [u32; 3],
    /// What hands an image, and an id without a class, to the renderer unless `skip_textures` is on, each
    /// with its prologue. They answer whether they did.
    #[serde(default)]
    pub drawn_assets: [[u32; 2]; 2],
    /// `RunService:IsClient()`, for any instance of a place: false only on the server of a test.
    #[serde(default)]
    pub is_client: u32,
    /// The byte of the switch `HideCursorForNonMouseUsers`: a game's pointer shows once a mouse is used.
    pub hide_pointer: u32,
    /// Where a view of the engine has what takes its input to the place, null while it has none.
    #[serde(default)]
    pub view_input: u32,
    /// The `i32` of the switch `DebugFRMQualityLevelOverride`: the quality level to draw at, 0 for none.
    pub quality: u32,
    /// Where the settings at `waits.eager_of` hold the level that is set by hand, 0 for Automatic.
    pub quality_set: u32,
    /// Numbers that say how much is kept for a person who looks at it.
    #[serde(default)]
    pub unseen: [u32; 6],
    /// Call in the Studio task that fills the Insert Object menu.
    #[serde(default)]
    pub insert_object: u32,
    /// Branch that clears and repopulates the Insert Service dialog on a new DataModel.
    #[serde(default)]
    pub insert_service: u32,
    /// The branch around the start's use of Studio's descriptions of the classes, the member it
    /// marks in them, what gives them (it reads them when nobody has yet) and its prologue, what
    /// finds a member's description, what the mark belongs to, and what lists the objects somebody
    /// often inserts in the hidden Insert Object list.
    #[serde(default)]
    pub descriptions: [u32; 7],
    /// The object on which Studio calls the marker. Older manifests used 0xb8.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_field: Option<u32>,
    /// Typesetter's destructor, prologue length, shaping buffer offset and its release.
    #[serde(default)]
    pub typesetter: [u32; 4],
    /// TextScaled search and its per-grapheme font lookup, each with its prologue length.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit_font: Option<[u32; 4]>,
    /// Two slots of the renderer's `FrameRateManager` under Stats, called before it gets another
    /// parent and before a child leaves it; where an Instance has its children, and a counter
    /// the function and the pointer it gets its number with; the function that returns the
    /// pointer as it is; and the four classes of counters.
    #[serde(default)]
    pub counters: [u32; 9],
    /// Getters of the last frame's triangle and draw call counts, with their prologue lengths.
    #[serde(default)]
    pub scene_counts: [[u32; 2]; 2],
    /// `done()`: the profiler counts a frame when it was drawn.
    pub frame_done: u32,
    /// `loaded(image)`, a function of its own: what `IsLoaded` of an `ImageLabel` and an `ImageButton`
    /// says. The image holds its texture at `texture`, whose virtual 2 tells whether it is there.
    pub loaded: u32,
    pub texture: u32,
    /// Where each of the two classes has its image.
    pub images: [u32; 2],
    /// `shoot(weak DataModel, request)`: a script's wish for a picture goes to the view of that DataModel.
    pub shoot: u32,
    pub shoot_prologue: u8,
    /// The text `EndTestFromAction`, which a Studio calls out to every Studio of the session when its
    /// test with several players ends.
    pub end_test: u32,
    pub waits: Waits,
    /// Of the engine: what has the camera, and of that the reflections; of these the room's rays;
    /// where the camera is; and of the rays the two places they were sent from last.
    pub rays: [u32; 6],
    /// Count of queued reflection jobs and the blend between the two indoor maps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reflections: Option<[u32; 2]>,
    /// How much of the sun the clouds leave: where what has the camera holds the clouds, and of these
    /// the byte that says it was measured, the number that is 0 while no measuring is under way, and
    /// the `f32`s drawn with now and measured last.
    pub clouds: [u32; 5],
    /// The kind of sky and the sky with atmosphere, both in the scene.
    #[serde(default)]
    pub sky: [u32; 2],
    /// The methods that check for pending light in the wrapper and in the CPU grid.
    #[serde(default)]
    pub light_grid: [u32; 2],
    /// Flag arguments to createTexture in the glyph atlas constructor.
    #[serde(default)]
    pub atlas_upload: Vec<u32>,
    /// The texture flags and the optional map in the dynamic texture manager.
    #[serde(default)]
    pub dynamic_upload: [u32; 2],
    /// The `f32` with how many pieces of terrain a frame had the time to give to the graphics card.
    pub pieces: u32,
    /// `None` for a release without the byte at `waits.eager`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terrain: Option<Terrain>,
    /// Studio's 16-byte geometry key, only when all its arithmetic is recognized.
    #[serde(default)]
    pub render_key: u32,
    /// Terrain cell classification and its material lookup. With the lookup
    /// inlined the second word is the grass index in the 23-entry table.
    #[serde(default)]
    pub terrain_cells: [u32; 2],
    /// The uniform-row loop in the terrain grid writer.
    #[serde(default)]
    pub terrain_row: u32,
    /// Short jumps to the mixed case and the suffix when the loop changes size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terrain_row_exits: Option<[u8; 2]>,
    /// Full runs in the terrain chunk decoder.
    #[serde(default)]
    pub terrain_run: u32,
    /// The branch that starts requesting even unused terrain textures once the view settles.
    #[serde(default)]
    pub terrain_prefetch: u32,
    /// SceneUpdater::notifySleeping, its prologue, LightObject's binding vftable and invalidate.
    #[serde(default)]
    pub light_sleep: (u32, u8, u32, u32),
    /// The corresponding binding and invalidate method of a ParticleEmitter (CustomEmitter).
    #[serde(default)]
    pub particle_sleep: (u32, u32),
    /// Studio's other particle binding, for Fire, Smoke and Sparkles.
    #[serde(default)]
    pub legacy_particle_sleep: (u32, u32),
    /// What brings the tree up to date in which a ScreenGui finds what is at a point, its prologue, and
    /// the two calls in which a script's question makes that tree.
    #[serde(default)]
    pub gui_tree: [u32; 4],
    /// The vftable of a ScreenGui.
    #[serde(default)]
    pub screen_gui: u32,
    /// The call that draws the picture around the selected object. What gets a DataModel's GuiService,
    /// what is selected there, the interface of an object, the class of a PlayerGui, and what looks after
    /// the selection as an interface in that is drawn. Where an interface has that it is enabled, an
    /// instance its class, and a class its number and how many come from it.
    #[serde(default)]
    pub selection: [u32; 10],
    /// What moves the text of a box so that the cursor shows. Whether services have fonts, and these;
    /// what opens and closes them; what rounds the room, fits a text into it, measures it, has its
    /// letters, has the place of the cursor, and moves the text. The vftable of a TextBox, what
    /// follows the keyboard, what draws a box, and what finds the letter at a point. What places the
    /// lines of a text, moves these, and asks for the letter there. The prologues of the two that find
    /// one. Which method of a canvas takes a text, where what follows the keyboard has a map by
    /// interface, and an entry of that its box. Engines that move only lines
    /// omit the eight steps from opening the fonts to moving a set text.
    #[serde(default)]
    pub slides: Vec<u32>,
    /// The part of a TextBox that measures the text, 80 bytes before its layout.
    #[serde(default)]
    pub text_measure: u32,
    /// Some layouts convert a character index to a cursor position and back before drawing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_indices: Option<[u32; 2]>,
    /// What fits a scaled text on a BillboardGui as Studio draws it. The calls with which a label, a
    /// button and a box ask how big their text is, what finds the interface of an object, the vftable
    /// of a BillboardGui, and what tells if an object and all above it are visible, finds the place of
    /// one, and the player at this computer. Where a billboard has that it is enabled, that it is in
    /// the view, that something else is drawn for it, and its room; where a place has its services,
    /// and a billboard the player it hides from. Where the three have the part that measures the text,
    /// and an interface the tree of what is where. The vftables of the three.
    #[serde(default)]
    pub boards: [u32; 21],
    /// What draws the interfaces on parts. The Workspace list, its bounds, the SurfaceGui drawing
    /// vftable and the function that draws its objects with its prologue size. Next the camera
    /// projection and the canvas method that tests whether a box is visible. Then
    /// what finds GuiService, and where that has that only CoreGui is drawn, and that the others are;
    /// what finds Players, where that has the player at this computer, what tells if that one edits,
    /// where it has its children, and the vftable of a PlayerGui; what finds StarterGui, and where that
    /// has that it is drawn; what finds CoreGui; and where all three have their list. Last the drawing
    /// vftable of a BillboardGui, which the same lists have.
    #[serde(default)]
    pub surfaces: [u32; 20],
    pub moved: Moved,
    pub effects: Effects,
    pub players: Players,
    pub rules: Vec<String>,
}

/// What a player that starts with its server needs until it is told where the server listens.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Players {
    /// `start(slot)` opens what the command line asks for. At `held` in the slot is the object that
    /// knows what it means.
    pub start: u32,
    pub start_prologue: u8,
    pub held: u32,
    /// `parse(options, argc, argv)` reads the command line of the process, `made(object, _, options)`
    /// makes that object of it.
    pub parse: u32,
    pub made: u32,
    /// The plugin router takes the same options before the place is opened.
    pub router: Option<(u32, u8)>,
    /// Plugin endpoint registration slots, Edit lookup and the returned endpoint's destructor.
    #[serde(default)]
    pub target: [u32; 3],
    /// `connect(this, _)` makes what a player reaches its server with, and `number(players, out, _, _)`
    /// a player on the server, which counts them.
    pub connect: u32,
    pub connect_prologue: u8,
    pub number: u32,
    pub number_prologue: u8,
    /// Studio's lookup for an existing DataModelPatchConfigurer, the patch it asks for and its vtable.
    #[serde(default)]
    pub patch: [u32; 3],
    /// Where Studio asks for storage to write the join index, shared strings and net assets.
    #[serde(default)]
    pub join_writes: [u32; 3],
}

/// Of what `RenderView` slot 44 (is everything loaded?) reads: a view holds its engine at `engine`,
/// and that holds each owner below at `_of`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Waits {
    pub engine: u32,
    /// How many files, and how many meshes, are still to come.
    pub files_of: u32,
    pub files: u32,
    pub meshes_of: u32,
    pub meshes: u32,
    /// `ready(textures)`: nothing that came is still to be unpacked and given to the graphics card.
    pub textures_of: u32,
    pub textures: u32,
    /// Of the textures, the queue of those under way, and in it how many they are.
    #[serde(default, skip_serializing_if = "is_none")]
    pub loads_of: u32,
    #[serde(default, skip_serializing_if = "is_none")]
    pub loads: u32,
    /// The byte of `RenderSettings.EagerBulkExecution`, which some releases don't have.
    #[serde(default, skip_serializing_if = "is_none")]
    pub eager_of: u32,
    #[serde(default, skip_serializing_if = "is_none")]
    pub eager: u32,
}

/// How a view makes terrain that changed anew, with the lengths of position-independent prologues.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Terrain {
    /// `prepare(terrain)`, a part of the step that has the place's lock.
    pub prepare: u32,
    pub prepare_prologue: u8,
    /// `levels(terrain, eye)`, in the step without it: lists what has to be made anew.
    pub levels: u32,
    pub levels_prologue: u8,
    /// `build(terrain)`, right after it: has what is listed made, at once while the byte at
    /// `waits.eager` is set, else by a queue.
    pub build: u32,
    /// How `levels` is given the eye: from the terrain to an object, from there to another, and the
    /// place in that.
    pub eye: [u32; 3],
    /// What the terrain draws, and the byte in it that says that `prepare` does both already.
    pub grid: [u32; 2],
    /// In the terrain, how much the queue has, and the list.
    pub count: u32,
    pub list: u32,
}

/// What moves particles, with the lengths of position-independent prologues. The first of two is an
/// emitter's, the second an explosion's.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Effects {
    /// Its constructor.
    pub made: [u32; 2],
    pub made_prologue: [u8; 2],
    /// `update(object)`: brings what draws it up to date.
    pub update: [u32; 2],
    pub update_prologue: [u8; 2],
    /// The receivers `(slot, more)` of `Emit` and `Clear`, functions of their own.
    pub emit: u32,
    pub clear: u32,
    /// `enable(emitter + settings, on)`
    pub enable: u32,
    pub enable_prologue: u8,
    /// `step(emitter, time, unscaled time, room, detail)` of what draws.
    pub step: u32,
    pub step_prologue: u8,
    /// `forward(emitter, steps)`
    pub forward: u32,
    /// Where a receiver has its emitter, and that what it is still to emit, its settings and whether it
    /// is on.
    pub receiver: u32,
    pub count: u32,
    pub settings: u32,
    pub enabled: u32,
    /// Where the object that draws has the emitter or explosion, what it draws an emitter or all those
    /// of an explosion with, and the steps that is still to go.
    pub of: [u32; 2],
    pub emitter: u32,
    pub emitters: Vec<u32>,
    pub frames: u32,
    /// Of what draws: how long a particle lives at most, and its `TimeScale`.
    pub life: u32,
    pub speed: u32,
    pub flat: Flat,
    pub names: Names,
    pub trails: Trails,
}

/// A figure keeps its name and its health as they were drawn.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Names {
    /// The slot of the method that draws them, and where a figure has the object with it.
    pub draw: u32,
    pub of: u32,
    /// `forget(figure)`
    pub forget: u32,
}

/// A `ParticleEmitter2D`, whose state both sides share, and the item that draws it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Flat {
    /// Its constructor, the receivers of `Emit` and `Clear`, `publish(this, part)` of its properties, and
    /// `burst(item, emitter)`, with the lengths of position-independent prologues.
    pub hooks: [u32; 5],
    pub prologues: [u8; 5],
    /// `set_rate(emitter, rate)` of what draws.
    pub set_rate: u32,
    /// Where it has its state, and that whether it is on.
    pub state_of: u32,
    pub enabled: u32,
    /// Of the item: the state, the rate, the steps to go and what is to be emitted.
    pub state: u32,
    pub rate: u32,
    pub forward: u32,
    pub emits: u32,
}

/// A `Trail` and what draws it, a node.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Trails {
    /// The slot of `provide(trail, old, new)`: it comes to a DataModel or leaves it.
    pub provide: u32,
    /// `Trail::Clear`, with the length of its position-independent prologue.
    pub cleared: u32,
    pub cleared_prologue: u8,
    /// The slot of `fire(event, trail)` of the event it raises, called for one from the other side.
    pub clears: u32,
    /// `place(node + view)` reads where the two attachments are.
    pub place: u32,
    /// The slot of `step(node + stepped)`, which `push(node)`es a pair of points.
    pub step: u32,
    pub push: u32,
    /// Of the trail: its attachments, `Lifetime`, `MinLength`, `Enabled`, and any instance's parent.
    pub ends: u32,
    pub lasts: u32,
    pub least: u32,
    pub enabled: u32,
    pub parent: u32,
    /// Of the node: two parts of it, the trail, its points and the number of their strand, whether the
    /// attachments have a place and the trail is on, the attachments and their places, and the shortest
    /// way and the lifetime of a new point.
    pub view: u32,
    pub stepped: u32,
    pub of: u32,
    pub points: u32,
    pub strand: u32,
    pub moves: u32,
    pub on: u32,
    pub held: u32,
    pub places: u32,
    pub shortest: u32,
    pub life: u32,
}

/// What Studio's renderer does to a part's place without drawing: told that a part moved, it reads
/// where the part is, and the engine works that out from the parts it is joined to.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Moved {
    /// `BasePart::notifyVisuallyMoved(part)` and its position-independent prologue length.
    pub moved: u32,
    pub moved_prologue: u8,
    /// `place(primitive + node_of)`; the primitive is held at `primitive_of` of the part.
    pub place: u32,
    pub node_of: u32,
    pub primitive_of: u32,
    /// Where a primitive and a `Workspace` hold their world.
    pub world_of: u32,
    pub workspace_world: u32,
    /// Worlds number the primitives they take in, from one count.
    pub number_of: u32,
    pub count: u32,
    /// The byte of a part whose bit 2 says that it belongs to a character. The renderer reads those
    /// later, all at once.
    pub character: u32,
}

/// The engine registers its frame event once, caching the type:
/// `static int t = QEvent::registerEventType(); register "RenderViewUpdate" -> t; return t;`
/// Also derives `DataModelPatchConfigurer`'s background-preload vtable slot so the bridge
/// skips speculative Edit/post-Play `DataModelPatch.rbxm` preloading while Play loads on demand.
/// See `Render::kept`, and `Render::kept_calls` with how far into the function each call is.
const KEPT: [&str; 6] = [
    "kept.milestone",
    "kept.record",
    "kept.numbers",
    "kept.texts",
    "kept.request",
    "kept.drawing",
];
const KEPT_CALLS: [(&str, u16); 8] = [
    ("calls.context", 0x159),
    ("calls.modules", 0x193),
    ("calls.milestone", 0x2bc),
    ("calls.history", 0x110),
    ("calls.line", 0x35),
    ("calls.line", 0x55),
    ("calls.line", 0x75),
    ("calls.line", 0x95),
];

/// A function that the bridge calls as it is, so its fields don't matter, and its prologue length.
fn whole_call(image: &Image, name: &str, new: u32) -> [u32; 2] {
    let found =
        kept::site(image, name, 0, new).and_then(|at| Ok([at, prologue(image, at)?.into()]));
    without(name, found).unwrap_or_default()
}

/// Three paths from a mesh to a hull. Only the middle one also passes the same points to the
/// voxel builder. Other callers of that builder can use a different kind of point.
fn hulls(image: &Image) -> Result<Vec<u32>> {
    // The last computation also takes count, shrink and limit on the stack. Its own fields
    // can move, since the bridge only passes its object through.
    let compute = image.known("hull.compute")?.at;
    let users = image.callers(compute)?;
    ensure!(users.len() == 3, "different hull computation callers");
    for from in users {
        let at = image.only_call(from, compute)?;
        let code = image.whole(from)?;
        let end = code.partition_point(|i| i.ip() < u64::from(at));
        let args = &code[end.saturating_sub(8)..end];
        let stack = |slot, op| {
            args.iter().any(|i| {
                i.mnemonic() == op
                    && i.op0_kind() == OpKind::Memory
                    && i.memory_base() == Register::RSP
                    && i.memory_displacement32() == slot
            })
        };
        let floats = args.iter().any(|i| {
            i.mnemonic() == Mnemonic::Xor
                && i.op0_register() == Register::R8D
                && i.op1_register() == Register::R8D
        });
        let stride = args.iter().any(|i| {
            i.op0_register() == Register::R9D
                && ((i.code() == Code::Mov_r32_imm32 && i.immediate32() == 12)
                    || (i.mnemonic() == Mnemonic::Lea && i.memory_displacement32() == 12))
        });
        ensure!(
            floats
                && stride
                && stack(32, Mnemonic::Mov)
                && stack(40, Mnemonic::Movss)
                && stack(48, Mnemonic::Movss),
            "different hull arguments"
        );
    }
    let mut sites = vec![compute, prologue(image, compute)?.into()];
    let voxels = image.known("hull.voxels")?.unmoved()?.at;
    if image.all("hull.points")?.is_empty() && image.all("hull.shape")?.is_empty() {
        // Before the second hull implementation, two mesh paths used
        // the same builder, and only the first also passed points to voxels.
        let [b] = image.callers(voxels)?[..] else {
            bail!("no single voxel path")
        };
        let code = image.whole(b)?;
        let mut builders = code.windows(5).filter(|w| {
            w[0].code() == Code::Lea_r64_m
                && w[0].op0_register() == Register::R9
                && w[1].mnemonic() == Mnemonic::Mov
                && w[1].op0_register() == Register::R8
                && w[2].mnemonic() == Mnemonic::Mov
                && w[2].op0_register() == Register::RDX
                && w[3].code() == Code::Lea_r64_m
                && w[3].op0_register() == Register::RCX
                && w[4].is_call_near()
        });
        let (Some(w), None) = (builders.next(), builders.next()) else {
            bail!("no single mesh builder")
        };
        let make = w[4].near_branch_target() as u32;
        let [first, c] = image.callers(make)?[..] else {
            bail!("different mesh paths")
        };
        let voxel = image.only_call(b, voxels)?;
        ensure!(
            first == b
                && code.windows(5).any(|v| {
                    v[4].ip32() == voxel
                        && v[0].op0_register() == Register::R9
                        && v[1].op0_register() == Register::R8
                        && v[2].op0_register() == Register::RDX
                        && v[2].op1_register() == w[1].op1_register()
                        && v[3].op0_register() == Register::RCX
                        && v[3].op1_register() == w[2].op1_register()
                }),
            "different voxel arguments"
        );
        sites.extend([image.only_call(b, make)?, image.only_call(c, make)?, voxel]);
        return Ok(sites);
    }
    let points = image.known("hull.points")?.unmoved()?.at;
    let make = image.known("hull.make")?.unmoved()?.at;
    let shape = image.known("hull.shape")?.unmoved()?.at;
    let [a, b, c] = image.callers(points)?[..] else {
        bail!("expected three mesh paths");
    };
    ensure!(
        image.callers(make)? == [b, c] && image.callers(shape)? == [a, b],
        "different ways to a hull"
    );
    sites.extend([
        image.only_call(b, make)?,
        image.only_call(c, make)?,
        image.only_call(b, voxels)?,
        image.only_call(a, points)?,
        image.only_call(b, points)?,
        image.only_call(c, points)?,
        image.only_call(a, shape)?,
        image.only_call(b, shape)?,
    ]);
    Ok(sites)
}

// Both mesh readers construct the same shape. Follow them back to the
// cache miss and forward to the three-vector groups shared between tests.
fn shared_hulls(image: &Image) -> Result<[u32; 4]> {
    let [a, b] = image.users("Decomp data has no children")?[..] else {
        bail!("different mesh readers");
    };
    let [build] = image.callers(a)?[..] else {
        bail!("no single mesh builder")
    };
    let [cache] = image.callers(build)?[..] else {
        bail!("no single hull cache")
    };
    let vt = image.class(".?AVbtConvexHullShape@RBX@@")?;
    let destroy = (*image.pe.derva::<u64>(vt)? - image.base) as u32;
    let make = image.nth_call(a, 3)?;
    ensure!(
        image.callers(b)? == [build]
            && image.nth_call(b, 3)? == make
            && image.users_of(vt)?.contains(&make),
        "different hull constructors"
    );

    // At a cache miss the 88-byte hull is followed by two pointers. The
    // builder takes an MSVC string, including the small-string case.
    let miss = image.only_call(cache, build)?;
    let owner = image.whole(cache)?;
    let pos = owner.partition_point(|i| i.ip32() < miss);
    let store =
        |i: &Instruction, d| i.code() == Code::Mov_rm64_r64 && i.memory_displacement32() == d;
    ensure!(
        pos >= 8
            && pos + 2 < owner.len()
            && owner[pos - 8].code() == Code::Mov_r32_imm32
            && owner[pos - 8].op0_register() == Register::ECX
            && owner[pos - 8].immediate32() == 104
            && store(&owner[pos + 1], 88)
            && store(&owner[pos + 2], 96)
            && owner[pos + 1].memory_base() == owner[pos + 2].memory_base(),
        "different hull record"
    );
    let body = image.whole(build)?;
    let field = |i: &Instruction, r, d| i.memory_base() == r && i.memory_displacement32() == d;
    ensure!(
        body.windows(5).any(|w| {
            w[0].code() == Code::Mov_rm8_r8
                && field(&w[0], Register::RCX, 84)
                && w[1].code() == Code::Mov_r64_rm64
                && field(&w[1], Register::RDX, 16)
                && w[2].code() == Code::Cmp_rm64_imm8
                && field(&w[2], Register::RDX, 24)
                && matches!(
                    (w[2].immediate8(), w[3].mnemonic()),
                    (16, Mnemonic::Jb) | (15, Mnemonic::Jbe)
                )
                && w[4].code() == Code::Mov_r64_rm64
                && field(&w[4], Register::RDX, 0)
        }),
        "different hull data or string layout"
    );
    // Release the shape through its virtual destructor, then clear it.
    let drop = exact_body::<40>(
        image,
        "405eec65be845ecf1a3e0789f44906d60de5f96d41621b33045e7c1dca37c453",
        &[],
    )
    .context("different hull release")?;

    let pack = image.nth_call(make, 1)?;
    let release = image.nth_call(destroy, 0)?;
    let points = image.only_call(make, pack)?;
    let free = image.only_call(destroy, release)?;
    let array = image.whole(pack)?;
    ensure!(
        image.callers(pack)? == [make]
            && image.nth_call(pack, 2)? == release
            && image.whole(make)?.windows(2).any(|w| w[1].ip32() == points
                && w[0].code() == Code::Lea_r64_m
                && w[0].op0_register() == Register::RCX
                && w[0].memory_displacement32() == 32)
            && image.whole(destroy)?.windows(2).any(|w| w[1].ip32() == free
                && w[0].code() == Code::Mov_r64_rm64
                && w[0].op0_register() == Register::RCX
                && field(&w[0], Register::RCX, 40))
            && [8, 16, 24].into_iter().all(|d| array
                .iter()
                .any(|i| store(i, d) && i.memory_base() == Register::RCX))
            && array.windows(3).any(|w| w[0].code() == Code::Lea_r64_m
                && w[0].op0_register() == Register::RCX
                && w[0].memory_index_scale() == 2
                && w[0].memory_base() == w[0].memory_index()
                && w[1].code() == Code::Shl_rm64_imm8
                && w[1].op0_register() == Register::RCX
                && w[1].immediate8() == 4
                && w[2].is_call_near()),
        "different hull point layout"
    );
    Ok([points, free, miss, drop])
}

/// A point or size given by reference. The three components are read separately or by their
/// addresses. Register allocation can change between builds.
fn vector_argument(code: &[Instruction], arg: Register) -> bool {
    let Some(save) = code
        .iter()
        .take_while(|i| !i.is_call_near())
        .find(|i| i.mnemonic() == Mnemonic::Mov && i.op1_register() == arg)
    else {
        return false;
    };
    let vector = |reg| {
        [0, 4, 8].into_iter().all(|d| {
            code.iter()
                .any(|i| i.memory_base() == reg && i.memory_displacement32() == d)
        })
    };
    if save.op0_kind() == OpKind::Register {
        return vector(save.op0_register());
    }
    save.memory_base() == Register::RSP
        && code.iter().any(|i| {
            i.code() == Code::Mov_r64_rm64
                && i.memory_base() == Register::RSP
                && i.memory_displacement32() == save.memory_displacement32()
                && vector(i.op0_register())
        })
}

/// A write to a frozen SharedTable releases the same two maps as destruction.
/// The object that owns them has its kind at byte 64. Its smaller subobjects
/// release the same pair but cannot be copied as a nine-word table.
fn table_release(image: &Image) -> Result<u32> {
    let write = *image
        .users("SharedTable is frozen")?
        .first()
        .context("no frozen table")?;
    let calls = image.calls(write)?;
    let maps = calls
        .windows(6)
        .find(|w| w[..2] == w[4..] && w[0] != w[1])
        .context("no pair of shared maps")?;
    let mut found = Vec::new();
    for at in image.callers(maps[0])? {
        let code = image.whole(at)?;
        if code.iter().take(6).any(|i| {
            i.code() == Code::Mov_r32_rm32
                && i.memory_base() == Register::RCX
                && i.memory_displacement32() == 64
        }) && image.calls(at)? == maps[..2]
            && [40, 24].iter().all(|&offset| {
                code.iter().any(|i| {
                    i.code() == Code::Mov_r64_rm64
                        && i.op0_register() == Register::RCX
                        && i.memory_displacement32() == offset
                })
            })
        {
            found.push(at);
        }
    }
    let [at] = found[..] else {
        bail!("different SharedTable release")
    };
    Ok(at)
}

fn checked_methods(image: &Image, rules: &mut Render) {
    let model = rules.world_step[1];
    let camera = || {
        let interpolate = image.user("Interpolation time must be positive.")?;
        let at = image.tail_jump(interpolate)?;
        ensure!(
            model != 0 && image.nth_call(at, 0)? == model,
            "interpolation asks no DataModel"
        );
        Ok(at)
    };
    let profile = || {
        let at = image.user("ScriptProfilerClientRequestData does not allow requesting profiler data client-to-client.")?;
        ensure!(
            model != 0 && image.nth_call(at, 0)? == model,
            "profiler asks no DataModel"
        );
        Ok(at)
    };
    let cast = || {
        let mut users = image
            .users("Attempt to shapecast with side length %f. The maximum side length is %f.")?;
        let frame = image.users("Invalid CFrame. Must contain finite values.")?;
        users.retain(|f| {
            frame.contains(f)
                && image
                    .whole(*f)
                    .is_ok_and(|code| vector_argument(&code, Register::R9))
        });
        // The general shape cast can contain the same checks, then
        // delegate to the block cast with just the size in R9.
        match users[..] {
            [at] => Ok(at),
            [a, b] if image.only_call(a, b).is_ok() => Ok(b),
            [a, b] if image.only_call(b, a).is_ok() => Ok(a),
            _ => bail!("no single block cast with a shape size"),
        }
    };
    let region = || {
        let at = image.known("region.terrain")?.unmoved()?.at;
        let [lo, hi, _] = image.calls(at)?[..] else {
            bail!("different region query")
        };
        for corner in [lo, hi] {
            let code = image.whole(corner)?;
            ensure!(
                [0x30, 0x34, 0x38].into_iter().all(|d| code
                    .iter()
                    .any(|i| i.memory_base() == Register::RCX && i.memory_displacement32() == d)),
                "different Region3 size"
            );
        }
        Ok(at)
    };
    let cancel = || {
        let at = image.user("AudioPlayer:Cancel(actionId)")?;
        ensure!(
            image
                .whole(at)?
                .iter()
                .take(8)
                .any(|i| i.code() == Code::Cmp_rm8_imm8
                    && i.memory_base() == Register::RDX
                    && i.memory_displacement32() == 8
                    && i.immediate8() == 0),
            "different optional action id"
        );
        Ok(at)
    };
    // A layout runs the script supplied for sorting only if its order is Custom (1).
    let sort = || {
        let at = image.user("Empty sort function")?;
        let [caller] = image.callers(at)?[..] else {
            bail!("different layout sort callers")
        };
        let code = image.whole(caller)?;
        let w = code
            .windows(6)
            .find(|w| {
                w[0].code() == Code::Add_rm64_imm8
                    && w[0].op0_register() == Register::RCX
                    && w[0].immediate8() == 0x38
                    && w[1].is_call_near()
                    && w[2].code() == Code::Cmp_rm32_imm8
                    && w[2].op0_register() == Register::EAX
                    && w[2].immediate8() == 1
                    && w[3].mnemonic() == Mnemonic::Jne
                    && w[5].is_call_near()
                    && w[5].near_branch_target() == u64::from(at)
            })
            .context("different layout sort order")?;
        Ok((at, w[1].near_branch_target() as u32))
    };
    let method = |name, found: Result<u32>| {
        without(
            name,
            found.and_then(|at| Ok([at, prologue(image, at)?.into()])),
        )
        .unwrap_or_default()
    };
    let sort = sort();
    rules.checked_calls[4] = sort.as_ref().map_or(0, |s| s.1);
    rules.checked_methods = [
        method("camera interpolation", camera()),
        method("script profiler player", profile()),
        method("block size", cast()),
        method("terrain region", region()),
        method("audio action", cancel()),
        method("layout sorting", sort.map(|s| s.0)),
    ];
    let selector = || {
        let class = image.calls(image.user("a pseudo-class name")?)?;
        let filter = image.user("Selector cannot start with a combinator here")?;
        ensure!(
            class.len() > 11
                && class[4] == class[6]
                && class[4] == class[11]
                && image.nth_call(class[4], 0)? == filter
                && image.nth_call(class[4], 2)? == filter,
            "different nested selectors"
        );
        Ok(class[4])
    };
    rules.nesting = [
        method("SharedTable release", table_release(image)),
        method("nested selectors", selector()),
    ];
    let responder = |name| {
        let at = image.method(image.class(name)?, 2)?;
        ensure!(
            image
                .whole(at)?
                .iter()
                .take(12)
                .any(|i| i.code() == Code::Mov_r64_rm64
                    && i.memory_base() == Register::RCX
                    && i.memory_displacement32() == 8),
            "different UI drag responder"
        );
        Ok(at)
    };
    let change = |name| {
        let at = image.user(name)?;
        ensure!(
            image
                .whole(at)?
                .iter()
                .any(|i| i.code() == Code::Mov_r64_rm64
                    && i.op0_register() == Register::RCX
                    && i.memory_displacement32() == 0x1f0),
            "different UI drag mover"
        );
        Ok(at)
    };
    rules.drag_changes = [
        method("offset drag", responder(".?AVOffsetUIDragResponder@RBX@@")),
        method("scale drag", responder(".?AVScaleUIDragResponder@RBX@@")),
        method(
            "drag property",
            change("[FLog::UIDragDetectorLog] Drag Disabled, ending drag"),
        ),
        method(
            "drag end",
            change("[FLog::UIDragDetectorLog] UIDragDetector::dragEnd"),
        ),
    ];
    let unchanged = |name| anyhow::Ok(image.known(name)?.unmoved()?.at);
    let world = || {
        // Only the receiver and arguments cross the bridge. Studio reads
        // the World pointer from its own model, at a field that moves.
        let at = image.known("world.advance")?.at;
        let code = image.whole(at)?;
        let saved = |arg| {
            code.iter()
                .take_while(|i| !i.is_call_near())
                .any(|i| i.op1_register() == arg)
        };
        ensure!(
            model != 0
                && image.nth_call(at, 0)? == model
                && saved(Register::XMM1)
                && saved(Register::R8),
            "different WorldModel step"
        );
        Ok(at)
    };
    let humanoid = || {
        let at = image.known("humanoid.added")?.at;
        let workspace = image.nth_call(at, 0)?;
        image.is(workspace, "instance.workspace")?.unmoved()?;
        ensure!(
            model != 0 && image.calls(at)?.contains(&model),
            "different Humanoid parent"
        );
        Ok((at, workspace))
    };
    let open = || {
        let at = image.known("script.open")?.at;
        // The script is a shared pointer passed by address, the line a 32-bit number.
        let code = image.whole(at)?;
        let takes = |reg| {
            code.iter()
                .take(20)
                .any(|i| i.mnemonic() == Mnemonic::Mov && i.op1_register() == reg)
        };
        ensure!(
            takes(Register::RDX) && takes(Register::R8D),
            "different script arguments"
        );
        Ok(at)
    };
    let flags = || {
        ensure!(!rules.unknown.lock.contains(&0), "no lock for the settings");
        unchanged("flags.length")
    };
    let humanoid = humanoid();
    rules.humanoid_workspace = humanoid.as_ref().map_or(0, |h| h.1);
    rules.object_checks = [
        method("spawn removal", unchanged("spawn.unregister")),
        method("WorldModel advance", world()),
        method("Humanoid ancestry", humanoid.map(|h| h.0)),
        method("script counterpart", unchanged("script.counterpart")),
        method("script opening", open()),
        method("settings count", flags()),
    ];
    if rules.layout_owner[0] != 0 {
        // layout_owner checked the node's owner and both words of the weak parent.
        rules.layout_parent = method("layout node parent", image.user(LAYOUT_LINK));
    }
}

fn physics_steps(image: &Image, [lock, unlock, _]: [u32; 3]) -> Result<[u32; 7]> {
    use Register::{R8, R9, RCX, RDX, XMM1};
    let method = |name, args: &[Register]| {
        let at = image.known(name)?.at;
        let code = image.whole(at)?;
        ensure!(
            args.iter().all(|arg| code.iter().take(24).any(|i| {
                matches!(i.mnemonic(), Mnemonic::Mov | Mnemonic::Movaps) && i.op1_register() == *arg
            })),
            "different arguments to {name}"
        );
        anyhow::Ok((at, u32::from(prologue(image, at)?)))
    };
    let (bodies, n) = method("steps.parts", &[RCX, RDX, R8, R9])?;
    let (workspace, w) = method("steps.workspace", &[RCX, XMM1, R8, R9])?;
    let (model, m) = method("steps.model", &[RCX, XMM1, R8, R9])?;
    // The notifier's first method uses the lock just before the set of
    // bodies. The four notifications that follow are empty in Studio.
    let table = image.class(".?AVStepPhysicsPropertyNotifier@RBX@@")?;
    let slots = image.pe.derva_slice::<u64>(table, 5)?;
    let first = slots[0].wrapping_sub(image.base) as u32;
    let calls = image.calls(first)?;
    let empty = slots[1].wrapping_sub(image.base) as u32;
    ensure!(
        calls.contains(&lock)
            && calls.contains(&unlock)
            && image
                .whole(first)?
                .iter()
                .any(|i| i.mnemonic() == Mnemonic::Lea
                    && i.memory_base() == RCX
                    && i.memory_displacement32() == 0x28)
            && slots[2..].iter().all(|s| *s == slots[1])
            && image.pe.derva_slice::<u8>(empty, 3)? == [0xc2, 0, 0],
        "different StepPhysics notifications"
    );
    Ok([bodies, n, workspace, w, model, m, table + 8])
}

fn table_row(image: &Image) -> Result<[u32; 3]> {
    let row = image.known("layout.row")?.at;
    let fallback = image.known("layout.measures")?.unmoved()?.at;
    ensure!(
        image
            .whole(row)?
            .iter()
            .take(28)
            .any(|i| i.code() == Code::Mov_r64_rm64
                && i.memory_base() == Register::RCX
                && i.memory_displacement32() == 0x78),
        "different parent of a table row"
    );
    Ok([row, prologue(image, row)?.into(), fallback])
}

/// The check for a negative cost jumps over the warning and a replacement
/// by one. Studio keeps zero in xmm7, but the cost moved between builds.
fn path_cost(image: &Image) -> Result<u32> {
    let at = image.user("The cost for %s should be a number.")?;
    let code = image.whole(at)?;
    let mut found = code.windows(2).filter(|w| {
        w[0].mnemonic() == Mnemonic::Comiss
            && w[0].len() == 3
            && w[0].op0_register() == Register::XMM7
            && w[0].op1_kind() == OpKind::Register
            && w[1].code() == Code::Jbe_rel8_64
            && code.iter().any(|i| {
                i.mnemonic() == Mnemonic::Movaps
                    && i.op1_register() == Register::XMM8
                    && i.next_ip() == w[1].near_branch_target()
            })
    });
    let test = found.next().context("missing path cost test")?[0];
    ensure!(
        found.next().is_none()
            && code
                .iter()
                .take_while(|i| i.ip() < test.ip())
                .any(|i| i.mnemonic() == Mnemonic::Xorps
                    && i.op0_register() == Register::XMM7
                    && i.op1_register() == Register::XMM7),
        "different test for a negative cost"
    );
    Ok(test.ip32())
}

/// StepPhysics in Workspace calls the same stepper for the first, repeated
/// and last steps. The stepper handles zero steps itself.
fn scripted_step(image: &Image) -> Result<[u32; 2]> {
    let workspace = image.known("steps.workspace")?.at;
    let calls = image.calls(workspace)?;
    let mut steps = Vec::new();
    for w in calls.windows(3).filter(|w| w[0] == w[1] && w[1] == w[2]) {
        if image.whole(w[0])?.iter().take(10).any(|i| {
            i.mnemonic() == Mnemonic::Test
                && i.op0_register() == Register::R8D
                && i.op1_register() == Register::R8D
        }) {
            steps.push(w[0]);
        }
    }
    let [step] = steps[..] else {
        bail!("different count for a scripted physics step")
    };
    Ok([step, prologue(image, step)?.into()])
}

/// At construction the stream reads the start and length of its string view
/// together to initialize the buffer's read area.
fn given_bytes(image: &Image) -> Result<u32> {
    let table = image.class(".?AVStringViewIStream@RBX@@")?;
    for at in image.users_of(table)? {
        if image.whole(at)?.windows(2).any(|w| {
            w[0].memory_base() == w[1].memory_base()
                && w[0].memory_base() != Register::RSP
                && [0, 1].into_iter().all(|i| {
                    w[i].code() == Code::Mov_r64_rm64
                        && w[i].memory_displacement32() == 0x68 + i as u32 * 8
                })
        }) {
            return Ok(table);
        }
    }
    bail!("different string view in a binary model")
}

/// The sweep subtracts the two ends of the position vector. The two early
/// failures report to the callback on that same job.
fn sweep_part(image: &Image) -> Result<[u32; 3]> {
    let error = image.user("Call to error function")?;
    let mut jobs = Vec::new();
    for at in image.callers(error)? {
        let code = image.decode(at)?;
        let reports = code
            .windows(3)
            .filter(|w| {
                w[0].mnemonic() == Mnemonic::Lea
                    && w[0].op0_register() == Register::RCX
                    && w[0].memory_displacement32() == 0x90
                    && w[2].is_call_near()
                    && w[2].near_branch_target() as u32 == error
            })
            .map(|w| w[0].memory_base())
            .collect::<Vec<_>>();
        let [job, same] = reports[..] else { continue };
        if same == job
            && code.windows(3).any(|w| {
                [0, 1].into_iter().all(|i| {
                    w[i].code() == Code::Mov_r64_rm64
                        && w[i].memory_base() == job
                        && w[i].memory_displacement32() == 0x60 + i as u32 * 8
                }) && w[2].mnemonic() == Mnemonic::Sub
                    && w[2].op0_register() == w[1].op0_register()
                    && w[2].op1_register() == w[0].op0_register()
            })
        {
            jobs.push(at);
        }
    }
    let [at] = jobs[..] else {
        bail!("different list of sweep positions")
    };
    Ok([at, prologue(image, at)?.into(), error])
}

/// The IK solver asks for the parts of both attachments, in succession.
/// Its update also asks five times for a pose, keeping the object weakly.
fn joint_pose(image: &Image) -> Result<[u32; 4]> {
    let parent = image.user("[FLog::Photo2Avatar] Parent of attachment is not a base part.")?;
    let part = image.nth_call(parent, 2)?;
    ensure!(
        part == image.nth_call(parent, 4)?,
        "different attachment parents"
    );
    let mut limits = Vec::new();
    for at in image.callers(part)? {
        let [_, first, second] = image.calls_of(at, part)?[..] else {
            continue;
        };
        if image.whole(at)?.windows(8).any(|w| {
            w[2].ip32() == first
                && w[7].ip32() == second
                && [0, 5].into_iter().all(|i| {
                    w[i].is_call_near()
                        && w[i + 1].op0_register() == Register::RCX
                        && w[i + 1].op1_register() == Register::RAX
                })
        }) {
            limits.push((at, first, second));
        }
    }
    let [(mut solver, first, second)] = limits[..] else {
        bail!("different joint limits")
    };
    for _ in 0..4 {
        let [update] = image.callers(solver)?[..] else {
            bail!("different IK chain")
        };
        solver = update;
    }
    let mut calls = image.calls(solver)?;
    calls.sort_unstable();
    let mut poses = Vec::new();
    for group in calls.chunk_by(|a, b| a == b).filter(|g| g.len() == 5) {
        let at = group[0];
        let code = image.whole(at)?;
        if [(Register::RCX, 0x40), (Register::R8, 0x38)]
            .into_iter()
            .all(|(base, field)| {
                code.iter().take(80).any(|i| {
                    i.code() == Code::Mov_r64_rm64
                        && i.memory_base() == base
                        && i.memory_displacement32() == field
                })
            })
        {
            poses.push(at);
        }
    }
    let [pose] = poses[..] else {
        bail!("different weak reference for a joint pose")
    };
    Ok([pose, prologue(image, pose)?.into(), first, second])
}

fn component_check(image: &Image) -> Result<u32> {
    let split = flag(image, "SimCsgSplitSingleChildComponentNodes")?;
    let at = image.user("Component index out of range")?;
    let code = image.whole(at)?;
    let mut branches = code.windows(2).filter(|w| {
        w[0].code() == Code::Cmp_rm8_imm8
            && w[0].immediate8() == 0
            && w[0].is_ip_rel_memory_operand()
            && w[0].ip_rel_memory_address() == split as u64
            && w[1].code() == Code::Je_rel32_64
    });
    let branch = branches.next().context("missing component check")?[1];
    let error = image.text("Component index out of range")?;
    ensure!(
        branches.next().is_none()
            && code.iter().any(|i| {
                i.mnemonic() == Mnemonic::Jae
                    && i.ip() > branch.ip()
                    && i.ip() < branch.near_branch_target()
                    && code.iter().any(|t| {
                        t.ip() == i.near_branch_target()
                            && t.is_ip_rel_memory_operand()
                            && t.ip_rel_memory_address() == error as u64
                    })
            }),
        "different test for an invalid component"
    );
    Ok(branch.ip32())
}

fn collision_shape(image: &Image) -> Result<[u32; 2]> {
    let at = image.nth_call(image.user("VoroCD buildVoroCD failed")?, 3)?;
    let code = image.whole(at)?;
    let reads = |offset| {
        code.iter().take(30).any(|i| {
            i.code() == Code::Mov_r64_rm64
                && i.memory_base() == Register::RDX
                && i.memory_displacement32() == offset
        })
    };
    ensure!(
        reads(0)
            && reads(16)
            && image
                .users("RSL::Deque out-of-bounds Access")?
                .contains(&at),
        "different vertex array for a collision shape"
    );
    Ok([at, prologue(image, at)?.into()])
}

fn union_uploads(image: &Image) -> Result<[u32; 8]> {
    let publish = image.known("union.publish")?;
    let wait = image.refers(publish, 0xc7)?;
    let forget = image.refers(publish, 0x26f)?;
    // Saving a local file gives the publisher the place's pending data.
    // The cleanup object can change size. We pass it straight through.
    let mut saves = Vec::new();
    for parent in image.callers(publish.at)? {
        for f in image.callers(parent)? {
            let code = image.whole(f)?;
            let field = |op, at| {
                code.iter().take(40).any(|i| {
                    i.mnemonic() == op
                        && i.memory_base() == Register::RDX
                        && i.memory_displacement32() == at
                })
            };
            if field(Mnemonic::Cmp, 0x3b8)
                && field(Mnemonic::Lea, 0x1f0)
                && matches!(image.calls(f)?[..], [_, a, send, b, ..] if send == parent && a == b)
            {
                saves.push(f);
            }
        }
    }
    let [save] = saves[..] else {
        bail!("no single local union save")
    };
    // Of two paths that discard uploads, only the first follows the wait.
    ensure!(
        image.only_call(publish.at, wait)? == publish.line(0xc7)?
            && image.calls_of(publish.at, forget)?.first() == Some(&publish.line(0x26f)?)
            && image.refers(publish, 0x38a)? == forget
            && image
                .whole(forget)?
                .iter()
                .take(16)
                .any(|i| i.mnemonic() == Mnemonic::Cmp
                    && i.op0_register() == Register::R8D
                    && i.try_immediate(1).ok() == Some(1)),
        "different union upload cleanup"
    );
    let code = image.whole(wait)?;
    ensure!(
        code.windows(5).any(|w| w[0].code() == Code::Mov_r64_rm64
            && w[0].memory_displacement32() == 8
            && w[1].memory_base() == w[0].op0_register()
            && w[1].memory_displacement32() == 0
            && w[2].mnemonic() == Mnemonic::Cmp
            && w[2].memory_base() == w[0].memory_base()
            && w[2].memory_displacement32() == 8
            && w[3].mnemonic() == Mnemonic::Je
            && w[4].memory_base() == w[1].op0_register()
            && w[4].memory_displacement32() == 0x30)
            && code.windows(2).any(|w| w[0].code() == Code::Mov_r64_rm64
                && w[0].memory_displacement32() == 0x30
                && w[1].code() == Code::Movzx_r32_rm8
                && w[1].memory_base() == w[0].op0_register()
                && w[1].memory_displacement32() == 0x80),
        "different union upload result"
    );
    // Both branches of the key method read two strings and add a pair.
    // Its second branch lies after a no-return call.
    let text = image.known("union.text")?.unmoved()?.at;
    let count = |code: &[Instruction], target| {
        code.iter()
            .filter(|i| i.is_call_near() && i.near_branch_target() as u32 == target)
            .count()
    };
    let mut keys = image.users("csgPublish")?;
    keys.retain(|&at| image.whole(at).is_ok_and(|code| count(&code, text) == 4));
    let [key] = keys[..] else {
        bail!("no single union upload key")
    };
    let code = image.whole(key)?;
    ensure!(
        [-0x30i32, -0x20].iter().all(|d| code
            .iter()
            .take(80)
            .any(|i| i.mnemonic() == Mnemonic::Lea
                && i.memory_displacement32() as i32 == *d
                && !matches!(i.memory_base(), Register::RBP | Register::RSP))),
        "different union data fields"
    );
    let mut adds = image
        .all("union.add")?
        .iter()
        .filter(|f| count(&code, f.at) == 2);
    let add = adds.next().context("missing union key insertion")?.at;
    ensure!(adds.next().is_none(), "multiple union key insertions");
    Ok([
        save,
        prologue(image, save)?.into(),
        key,
        prologue(image, key)?.into(),
        publish.line(0xc7)?,
        publish.line(0x26f)?,
        text,
        add,
    ])
}

fn checked_calls(image: &Image) -> [u32; 5] {
    let cells = || {
        let f = image.known("region.cells")?.unmoved()?.at;
        ensure!(
            image.users("Region is too large")?.contains(&f),
            "different terrain region limit"
        );
        let at = image.nth_call(f, 2)?;
        let code = image.whole(at)?;
        ensure!(
            (0..6).all(|n| code
                .iter()
                .take(20)
                .any(|i| i.mnemonic() == Mnemonic::Movsxd
                    && i.memory_base() == Register::RCX
                    && i.memory_displacement32() == n * 4)),
            "different box of terrain cells"
        );
        image.only_call(f, at)
    };
    let paths = || {
        let at = image.user("PathfindingService: path request is too long.")?;
        let code = image.whole(at)?;
        ensure!(
            vector_argument(&code, Register::RDX) && vector_argument(&code, Register::R8),
            "different path endpoints"
        );
        let [a, b] = image.callers(at)?[..] else {
            bail!("different path requests")
        };
        Ok([image.only_call(a, at)?, image.only_call(b, at)?])
    };
    let markers = || {
        let from =
            image.users("Error decoding Timing data for MarkerCurve. Instance likely corrupted")?;
        let readers =
            image.users("Could not verify MarkerCurve integrity. Instance likely corrupted.")?;
        // A second format passes a different object. Here the reader checks the string's
        // length in its second argument. Its call can follow a no-return error branch.
        let mut calls = Vec::new();
        for read in readers {
            if image.whole(read)?.iter().take(32).any(|i| {
                i.mnemonic() == Mnemonic::Cmp
                    && i.memory_base() == Register::RDX
                    && i.memory_displacement32() == 16
            }) {
                for &f in &from {
                    for i in image.whole(f)? {
                        if i.is_call_near() && i.near_branch_target() == u64::from(read) {
                            calls.push(i.ip() as u32);
                        }
                    }
                }
            }
        }
        let [at] = calls[..] else {
            bail!("no single reader of marker names")
        };
        Ok(at)
    };
    let [a, b] = without("path endpoints", paths()).unwrap_or_default();
    [
        without("terrain cells", cells()).unwrap_or_default(),
        a,
        b,
        without("marker names", markers()).unwrap_or_default(),
        0,
    ]
}

/// A change goes to every listener, then to the ones for this property. The latter already
/// use the queue in parallel. Find how they do that, to put the former on it too.
fn property_calls(image: &Image) -> Result<[u32; 6]> {
    let changed = image.known("instance.changed")?.unmoved()?.at;
    let code = image.whole(changed)?;
    let [_, table, _, property, _, call, ..] = code[..] else {
        bail!("different property wrapper")
    };
    ensure!(
        table.mnemonic() == Mnemonic::Lea
            && table.is_ip_rel_memory_operand()
            && property.op1_register() == Register::RDX
            && property.memory_base() == Register::RSP
            && property.memory_displacement32() == 0x28
            && call.is_call_near(),
        "different change signal"
    );
    let tell = call.near_branch_target() as u32;
    let [_, list, _, _, _, one, _] = image.calls(tell)?[..] else {
        bail!("different property listeners")
    };
    let code = image.whole(tell)?;
    ensure!(
        code.windows(6).any(|w| w[0].memory_displacement32() == 0x48
            && w[3].mnemonic() == Mnemonic::Cmp
            && w[3].memory_displacement32() == 8
            && w[5].is_call_near()
            && w[5].near_branch_target() == u64::from(list)),
        "different Changed listener"
    );
    let [queue, make, more, ..] = image.calls(one)?[..] else {
        bail!("no parallel queue")
    };
    ensure!(
        queue == list
            && image
                .whole(one)?
                .iter()
                .any(|i| i.code() == Code::Add_rm64_imm8
                    && i.memory_displacement32() == 8
                    && i.immediate8() == 32),
        "different parallel call size"
    );
    let [room] = image.calls(make)?[..] else {
        bail!("different parallel call allocator")
    };
    ensure!(
        image
            .whole(make)?
            .iter()
            .any(|i| i.code() == Code::Or_rm64_imm8 && i.immediate8() == 4)
            && image
                .whole(more)?
                .iter()
                .filter(|i| i.code() == Code::Sar_rm64_imm8 && i.immediate8() == 5)
                .count()
                >= 2,
        "different parallel call storage"
    );
    Ok([
        call.ip() as u32,
        table.ip_rel_memory_address() as u32,
        tell,
        list,
        more,
        room,
    ])
}

/// The added child is a shared pointer between the signal's vtable and a byte.
/// Kind zero distinguishes ChildAdded from the removal before it.
fn child_signal(image: &Image, change: u32, list: u32) -> Result<u32> {
    let table = image.class(".?AVChildAddedSignalData@RBX@@")?;
    let code = image.whole(change)?;
    let w = code
        .windows(16)
        .find(|w| {
            w[0].is_ip_rel_memory_operand() && w[0].ip_rel_memory_address() == u64::from(table)
        })
        .context("no ChildAdded signal in a change of Parent")?;
    ensure!(
        w[0].mnemonic() == Mnemonic::Lea
            && w[5].has_lock_prefix()
            && w[5].mnemonic() == Mnemonic::Inc
            && w[5].memory_displacement32() == 8
            && w[10..12].iter().any(|i| i.code() == Code::Mov_rm8_r8)
            && w[12].mnemonic() == Mnemonic::Lea
            && w[12].op0_register() == Register::R8
            && w[12].memory_base() == w[1].memory_base()
            && w[12].memory_displacement32() == w[1].memory_displacement32()
            && w[13].mnemonic() == Mnemonic::Xor
            && w[13].op0_register() == Register::EDX
            && w[13].op1_register() == Register::EDX
            && w[15].is_call_near(),
        "different ChildAdded signal"
    );
    let tell = w[15].near_branch_target() as u32;
    ensure!(
        matches!(image.calls(tell)?[..], [queue, _, _] if queue == list && queue != 0),
        "different ChildAdded queue"
    );
    Ok(w[15].ip32())
}

fn terrain_contacts(image: &Image) -> Result<[u32; 6]> {
    let part = image.known("touch.part")?.at;
    // The filter and shape byte below are all we use from this method.
    let pair = image.known("touch.pair")?.at;
    let terrain = image.known("touch.terrain")?.at;
    // The third argument is a float for terrain and another part for a pair.
    let code = image.whole(part)?;
    let asks = |callee, arg| {
        code.windows(4).any(|w| {
            w[0].op0_register() == arg
                && w[1].op0_register() == Register::RDX
                && w[2].op0_register() == Register::RCX
                && w[3].is_call_near()
                && w[3].near_branch_target() == u64::from(callee)
        })
    };
    ensure!(
        asks(terrain, Register::XMM2) && asks(pair, Register::R8),
        "different contact tests"
    );
    let code = image.whole(pair)?;
    let filter = image.nth_call(pair, 0)?;
    ensure!(
        code.windows(3).any(|w| w[0].mnemonic() == Mnemonic::Test
            && w[0].op0_register() == Register::R9L
            && w[1].mnemonic() == Mnemonic::Je
            && w[2].is_call_near()
            && w[2].near_branch_target() == u64::from(filter))
            && code
                .iter()
                .filter(|i| i.memory_displacement32() == 0x1bf && i.memory_size().size() == 1)
                .count()
                >= 2,
        "different pair filter or shape byte"
    );
    Ok([
        part,
        prologue(image, part)?.into(),
        pair,
        prologue(image, pair)?.into(),
        filter,
        terrain,
    ])
}

fn style_link(image: &Image) -> Result<[u32; 3]> {
    let link = image.known("style.moves")?.unmoved()?.at;
    let base = image.known("style.base")?.at;
    let code = image.whole(link)?;
    ensure!(
        code.iter()
            .any(|i| i.memory_base() == Register::RDX && i.memory_displacement32() == 8)
            && code
                .iter()
                .any(|i| i.memory_displacement32() == 0x60 && i.memory_size().size() == 8)
            && code
                .iter()
                .any(|i| i.is_jmp_short_or_near() && i.near_branch_target() == u64::from(base)),
        "different StyleLink ancestry change"
    );
    Ok([link, prologue(image, link)?.into(), base])
}

fn drag_detector(image: &Image, name: &str, ask: u16, load: u16, field: u32) -> Result<[u32; 3]> {
    let f = image.known(name)?.same_on(&[ask, load])?;
    let at = f.line(ask)?;
    let mover = f.line(load)?;
    let code = image.whole(f.at)?;
    let get = code
        .iter()
        .find(|i| i.ip() == u64::from(mover))
        .context("missing mover read")?;
    ensure!(
        get.code() == Code::Mov_r64_rm64
            && get.op0_register() == Register::RCX
            && get.memory_displacement32() == field,
        "different mover"
    );
    // The question and the read of the mover are on the same detector.
    ensure!(
        at < mover
            && code.windows(2).any(|w| w[0].op0_register() == Register::RCX
                && w[0].op1_register() == get.memory_base()
                && w[1].ip() == u64::from(at)
                && w[1].is_call_near()),
        "different last query on detector"
    );
    Ok([f.at, prologue(image, f.at)?.into(), at])
}

fn drag_turn(image: &Image) -> Result<u32> {
    // The object's turn and that of the drag, less what the call returns a pointer to.
    let code = image.whole(image.known("drag.ui")?.at)?;
    let mut found = code.windows(6).filter(|w| {
        w[0].is_call_near()
            && !w[1..].iter().any(|i| i.is_call_near())
            && w[1..].windows(2).any(|p| {
                p[0].mnemonic() == Mnemonic::Addss
                    && p[0].op0_register() == p[1].op0_register()
                    && p[1].code() == Code::Subss_xmm_xmmm32
                    && p[1].memory_base() == Register::RAX
                    && p[1].memory_displacement32() == 0
            })
    });
    let at = found.next().context("no turn of a reference")?[0].ip32();
    ensure!(found.next().is_none(), "several turns of a reference");
    Ok(at)
}

fn animation_track(image: &Image) -> Result<[u32; 3]> {
    let slot = image.class(".?AVAnimationTrack@RBX@@")? + 44 * 8;
    let at = (*image.pe.derva::<u64>(slot)?).wrapping_sub(image.base) as u32;
    let load = image.nth_call(at, 1)?;
    ensure!(
        image
            .users("Cannot load an animation with an empty assetId.")?
            .contains(&load)
            && image
                .users("Cannot load the AnimationClipProvider Service.")?
                .contains(&load),
        "different AnimationTrack loader"
    );
    // Take the same error writer as a failed load. MessageError is 3.
    let format = "Failed to load animation with sanitized ID %s: %s";
    let text = image.text(format)?;
    let code = image.whole(image.user(format)?)?;
    let send = code
        .windows(3)
        .find(|w| {
            w[0].mnemonic() == Mnemonic::Lea
                && w[0].op0_register() == Register::RDX
                && w[0].is_ip_rel_memory_operand()
                && w[0].ip_rel_memory_address() == u64::from(text)
                && w[1].code() == Code::Mov_r32_imm32
                && w[1].op0_register() == Register::ECX
                && w[1].immediate32() == 3
                && w[2].is_call_near()
        })
        .context("different animation error output")?;
    Ok([
        at,
        prologue(image, at)?.into(),
        send[2].near_branch_target() as u32,
    ])
}

fn samples(image: &Image) -> Result<[u32; 7]> {
    use Register::{EDX, R8, R9D, RCX, RDX};
    let sample = image.class(".?AVSampleSoftware@FMOD@@")?;
    let position = image.method(sample, 1)?;
    let [load] = image.callers(position)?[..] else {
        bail!("no single sample loader")
    };
    // At the end of decoding SystemI resets the position on the sample
    // whose aligned data it has just filled.
    let body = image.whole(load)?;
    let done = image.only_call(load, position)?;
    let i = body.partition_point(|i| i.ip32() < done);
    ensure!(
        i >= 2
            && body[i - 2].mnemonic() == Mnemonic::Xor
            && body[i - 2].op0_register() == EDX
            && body[i - 2].op1_register() == EDX
            && body[i - 1].op0_register() == RCX
            && body[..i].iter().any(|j| j.code() == Code::Mov_r64_rm64
                && j.memory_base() == body[i - 1].op1_register()
                && j.memory_displacement32() == 0x160),
        "different sample data"
    );
    // The sample releases two different buffers. Only the allocation
    // immediately following that data pointer can have a shared view.
    let release = image.whole(image.method(sample, 3)?)?;
    let mut frees = release.windows(9).filter(|w| {
        w[0].code() == Code::Mov_r64_rm64
            && w[0].op0_register() == RDX
            && w[0].memory_displacement32() == 0x168
            && w[3].is_ip_rel_memory_operand()
            && w[3].op0_register() == RCX
            && w[4].is_ip_rel_memory_operand()
            && w[4].mnemonic() == Mnemonic::Lea
            && w[4].op0_register() == R8
            && w[5].op0_register() == R9D
            && w[5].try_immediate(1).ok() == Some(0x48)
            && w[6].code() == Code::Mov_r64_rm64
            && w[6].op0_register() == RCX
            && w[6].memory_base() == RCX
            && w[6].memory_displacement32() == 0x1a0
            && w[7].is_call_near()
            && w[8].memory_base() == w[0].memory_base()
            && w[8].memory_displacement32() == 0x168
            && w[8].try_immediate(1).ok() == Some(0)
    });
    let free = frees.next().context("missing sample release")?;
    ensure!(frees.next().is_none(), "ambiguous sample release");
    Ok([
        done,
        free[7].ip32(),
        position,
        free[7].near_branch_target() as u32,
        sample,
        free[3].ip_rel_memory_address() as u32,
        free[4].ip_rel_memory_address() as u32,
    ])
}

fn vorbis(image: &Image) -> Result<[u32; 7]> {
    use Register::{RBX, RCX, RDI, RDX};
    let start = image.user("FmodVorbisBookInitDecode")?;
    let decode = image.nth_call(start, 8)?;
    // The second initializer shares a function with the loop that clears
    // partially initialized books. Cover every caller of both operations.
    let other = |at, first| match image.callers(at)?[..] {
        [a, b] if a == first => Ok(b),
        [a, b] if b == first => Ok(a),
        _ => bail!("different Vorbis callers"),
    };
    let retry = other(decode, start)?;
    let clear = image.nth_call(retry, 0)?;
    let end = other(clear, retry)?;
    let code = image.whole(decode)?;
    let cleanup = image.whole(clear)?;
    let tables = [24, 32, 40, 48, 56];
    ensure!(
        image.calls(clear)?.len() == tables.len()
            && cleanup
                .iter()
                .filter(|i| i.code() == Code::Mov_r64_rm64 && i.op0_register() == RDX)
                .map(Instruction::memory_displacement32)
                .eq(tables)
            && tables
                .iter()
                .all(|&d| code.iter().any(|i| i.code() == Code::Mov_rm64_r64
                    && i.memory_base() == RDI
                    && i.memory_displacement32() == d))
            && [4, 8, 64, 68]
                .iter()
                .all(|&d| code.iter().any(|i| i.code() == Code::Mov_rm32_r32
                    && i.memory_base() == RDI
                    && i.memory_displacement32() == d))
            && [4, 8, 16, 20, 24, 32, 40].iter().all(|&d| code
                .iter()
                .any(|i| i.memory_base() == RBX && i.memory_displacement32() == d)),
        "different Vorbis book layout"
    );
    // The compiler can introduce extra calls before map type one's
    // quantization count. It converts the dimension and reads the entry count.
    let mut counts = Vec::new();
    for f in image.calls(decode)? {
        let body = image.whole(f)?;
        if [0, 4].iter().all(|&d| {
            body.iter().any(|i| {
                i.memory_base() == RCX
                    && i.memory_displacement32() == d
                    && i.code() == Code::Mov_r32_rm32
            })
        }) && body.iter().any(|i| i.mnemonic() == Mnemonic::Cvtsi2ss)
        {
            counts.push(f);
        }
    }
    let [quants] = counts[..] else {
        bail!("no unique Vorbis quantization count")
    };
    Ok([
        image.only_call(end, clear)?,
        image.only_call(retry, clear)?,
        image.only_call(start, decode)?,
        image.only_call(retry, decode)?,
        clear,
        decode,
        quants,
    ])
}

fn voice_speed(image: &Image) -> Result<u32> {
    let slot = image.class(".?AVChannelSoftware@FMOD@@")? + 13 * 8;
    let at = image.pe.derva::<u64>(slot)?.wrapping_sub(image.base) as u32;
    let code = image.whole(at)?;
    let channel = code.first().context("empty voice method")?;
    ensure!(
        channel.code() == Code::Mov_r64_rm64
            && channel.op0_register() == Register::RAX
            && channel.memory_base() == Register::RCX
            && channel.memory_displacement32() == 0x18
            && code.iter().take(10).any(|i| i.mnemonic() == Mnemonic::Mulss
                && i.memory_base() == Register::RAX
                && i.memory_displacement32() == 0x7c),
        "different voice pitch"
    );
    Ok(slot)
}

fn terrain_loader(image: &Image) -> Result<u32> {
    let done = image.user(
        "[FLog::Graphics] Discarding terrain texture-pack completion: loaded={} current={}",
    )?;
    let [load] = image.callers(done)?[..] else {
        bail!("no single terrain texture loader")
    };
    Ok(load)
}

fn materials(image: &Image, rules: &Render) -> Result<([u32; 17], u32)> {
    let known = |name| anyhow::Ok(image.known(name)?.unmoved()?.at);
    let switch = image.known("materials.switch")?.at;
    let load = image.known("materials.load")?.at;
    let maps = image.known("materials.maps")?;
    let progress = image.known("materials.progress")?;
    let enter = image.known("materials.enter")?;
    let retry = image.known("materials.retry")?;
    let queue = known("materials.queue")?;
    let ask = known("materials.ask")?;
    let shared = known("materials.job")?;
    let reset = known("materials.reset")?;
    let [lock, unlock, _] = rules.unknown.lock;
    // Both the change of place and adding a material use the same list.
    let fields = |at, offsets: &[u32]| {
        let code = image.whole(at)?;
        ensure!(
            offsets.iter().all(|d| code.iter().any(|i| !matches!(
                i.memory_base(),
                Register::None | Register::RSP | Register::RBP
            ) && i.memory_displacement32() == *d)),
            "different material fields at {at:#x}"
        );
        Ok(())
    };
    fields(switch, &[0x1618, 0x19d0, 0x19d8])?;
    // The state, map mask, results and timers belong to the pack. Check
    // the same layout in its constructor, retry and progress methods.
    let shift = if enter.unmoved().is_ok() && retry.unmoved().is_ok() {
        0
    } else {
        let step = image.one(progress.line(0x51)?)?;
        let shift = step.memory_displacement32().wrapping_sub(0x368);
        ensure!(
            step.code() == Code::Mov_r64_rm64 && shift == 16,
            "different material pack"
        );
        fields(enter.at, &[0x37c + shift, 0x37d + shift])?;
        fields(retry.at, &[0x1f4 + shift, 0x1fc + shift, 0x37d + shift])?;
        shift
    };
    fields(
        progress.at,
        &[0x1c0, 0x1f4, 0x1fc, 0x330, 0x340, 0x368].map(|d| d + shift),
    )?;
    fields(queue, &[0x248, 0xa0])?;
    fields(maps.at, &[0x1618, 0x1e0])?;
    let request = image.known("materials.map")?;
    fields(request.at, &[0x1e0, 0xa0])?;
    // The branch that reloads an image follows a no-return call and its int3.
    let calls = image.whole(queue)?;
    let locks = image.calls(load)?;
    ensure!(
        [ask, load].iter().all(|&target| calls
            .iter()
            .any(|i| i.is_call_near() && i.near_branch_target() == u64::from(target)))
            && image.only_call(enter.at, retry.at).is_ok()
            && image.refers(progress, 0x32c)? == shared
            && image.refers(maps, 0x626)? == reset
            && [lock, unlock].iter().all(|f| *f != 0 && locks.contains(f)),
        "different material queue"
    );
    let map = image.refers(maps, 0x72b)?;
    ensure!(
        map == image.refers(request, 0x2a3)?
            && image
                .whole(map)?
                .iter()
                .take(12)
                .any(|i| i.code() == Code::Cmp_rm8_imm8
                    && i.memory_base() == Register::RDX
                    && i.memory_displacement32() == 0xa0
                    && i.immediate8() == 1),
        "different material request"
    );
    // It asks a function of its own whether the image is one of a material's maps.
    let is_map = [
        0x0f, 0xb6, 0x81, 0xd0, 0, 0, 0, 0x3c, 0x12, 0x77, 0x0d, 0xb9, 0x80, 0x73, 0x06, 0,
    ];
    let code = image.pieces(map)?;
    let called = code.iter().any(|i| {
        i.is_call_near()
            && image
                .pe
                .derva_slice::<u8>(i.near_branch_target() as u32, 16)
                .is_ok_and(|b| b == is_map)
    });
    // The compiler also puts the same bit test in the request itself.
    let inline = code.windows(12).any(|w| {
        w[0].code() == Code::Movzx_r32_rm8
            && w[0].memory_displacement32() == 0xd0
            && w.iter()
                .any(|i| i.mnemonic() == Mnemonic::Cmp && i.try_immediate(1).ok() == Some(0x12))
            && w.iter().any(|i| i.try_immediate(1).ok() == Some(0x67380))
            && w.iter().any(|i| i.mnemonic() == Mnemonic::Bt)
    });
    ensure!(called || inline, "different kinds of material maps");
    // Close to the question for an image is the one whether it is still to get finer.
    // Its two bytes hold three mip levels in nibbles. Registers and
    // instruction order change when the compiler chooses another minimum.
    let finer = |at| -> Option<u32> {
        let read = |i: &Instruction, field| {
            i.code() == Code::Movzx_r32_rm8
                && i.memory_base() == Register::RCX
                && i.memory_displacement32() == field
        };
        if !read(&image.one(at).ok()?, 0x185) {
            return None;
        }
        let code = image.pieces(at).ok()?;
        let count = |op, n| {
            code.iter()
                .filter(|i| i.mnemonic() == op && i.try_immediate(1).ok() == Some(n))
                .count()
        };
        (code.len() < 24
            && code.iter().take(5).any(|i| read(i, 0x184))
            && count(Mnemonic::And, 15) == 2
            && count(Mnemonic::Shr, 4) == 1
            && count(Mnemonic::Cmp, 15) == 1
            && code
                .iter()
                .filter(|i| i.mnemonic() == Mnemonic::Ret)
                .count()
                == 2)
            .then_some(at)
    };
    let mut finer = (ask - 0x800..ask + 0x800).step_by(16).filter_map(finer);
    let (Some(finer), None) = (finer.next(), finer.next()) else {
        bail!("no single question whether an image gets finer")
    };
    // Two paths queue an old image then mark it as a renewal. The marker is
    // only a store of 2 to the picture state and a return.
    let renewal = |name, line| {
        let f = image.known(name)?;
        let at = f.line(line)?;
        let mark = image.refers(f, line)?;
        ensure!(
            image.refers(f, line - 14)? == load
                && image.only_call(f.at, mark)? == at
                && image.pe.derva_slice::<u8>(mark, 8)? == [0xc6, 0x81, 0x90, 0, 0, 0, 2, 0xc3],
            "different picture renewal"
        );
        Ok(at)
    };
    // The two kinds of pack bind callbacks with different capture sizes.
    let callback = |at, bytes| {
        let code = image.whole(at)?;
        let mut found = code.windows(4).filter(|w| {
            w[0].mnemonic() == Mnemonic::Lea
                && w[0].is_ip_rel_memory_operand()
                && w[1].code() == Code::Mov_rm64_r64
                && w[1].memory_base() == Register::RSP
                && w[1].memory_displacement32() == 0x20
                && w[1].op1_register() == w[0].op0_register()
                && w[2].op0_register() == Register::R9
                && w[3].code() == Code::Mov_r32_imm32
                && w[3].op0_register() == Register::EDX
                && w[3].immediate32() == bytes
        });
        let table =
            found.next().context("missing material callback")?[0].ip_rel_memory_address() as u32;
        let target = image.pe.derva::<u64>(table)?.wrapping_sub(image.base) as u32;
        ensure!(
            found.next().is_none() && !image.is_code(table) && image.is_code(target),
            "different material callback"
        );
        Ok(table)
    };
    // The terrain renderer hands the same list to the status query and then
    // to the loader. Its position in the renderer can change between builds.
    let ground = terrain_loader(image)?;
    let [caller] = image.callers(ground)?[..] else {
        bail!("no single caller of terrain texture loader")
    };
    let call = image.only_call(caller, ground)?;
    let code = image.whole(caller)?;
    let w = code
        .windows(5)
        .find(|w| w[4].ip32() == call)
        .context("no terrain texture list")?;
    let images = w[0].memory_displacement32();
    ensure!(
        w[1].is_call_near()
            && w[3].mnemonic() == Mnemonic::Movzx
            && [w[0], w[2]].iter().all(|i| i.code() == Code::Mov_r64_rm64
                && i.op0_register() == Register::RCX
                && i.memory_base() == w[0].memory_base()
                && i.memory_index() == Register::None
                && i.memory_displacement32() == images)
            && image
                .whole(ground)?
                .iter()
                .any(|i| i.code() == Code::Inc_rm32
                    && i.memory_index() == Register::None
                    && i.memory_displacement32() == 0x88),
        "different terrain texture list"
    );
    let terrain = rules.headless.terrain.as_ref().context("missing terrain")?;
    fields(terrain.prepare, &[images])?;
    let sites = [
        switch,
        prologue(image, switch)?.into(),
        renewal("materials.refresh", 0x1bb)?,
        renewal("materials.resume", 0x30d)?,
        images,
        reset,
        ask,
        known("materials.free")?,
        shared,
        lock,
        unlock,
        callback(ground, 0x28)?,
        callback(maps.at, 0x1d0)?,
        map,
        retry.at,
        load,
        finer,
    ];
    Ok((sites, shift))
}

/// Where the number of Qt's event for a new picture is kept.
fn update_event_type(image: &Image) -> Result<u32> {
    let f = image.user("RenderViewUpdate")?;
    let register = image.import_slot("Qt5Core.dll", "?registerEventType@QEvent@@SAHH@Z")?;
    let code = image.decode(f)?;
    let call = code
        .iter()
        .position(|i| {
            i.mnemonic() == Mnemonic::Call
                && i.is_ip_rel_memory_operand()
                && i.ip_rel_memory_address() == u64::from(register)
        })
        .with_context(|| format!("{f:#x} does not call QEvent::registerEventType"))?;
    // The result moves from eax to a register that is stored to the cache.
    let mut holders = vec![Register::EAX];
    let mut cache = None;
    for i in &code[call + 1..] {
        if i.code() == Code::Mov_r32_rm32 && holders.contains(&i.op1_register()) {
            holders.push(i.op0_register());
        } else if i.code() == Code::Mov_rm32_r32
            && i.is_ip_rel_memory_operand()
            && holders.contains(&i.op1_register())
        {
            cache = Some(i.ip_rel_memory_address() as u32);
            break;
        }
    }
    let cache = cache.with_context(|| format!("{f:#x} does not cache the registered type"))?;
    // The fast path returns the cached value.
    ensure!(
        code[..call].iter().any(|i| i.code() == Code::Mov_r32_rm32
            && i.is_ip_rel_memory_operand()
            && i.ip_rel_memory_address() == u64::from(cache)),
        "{f:#x} does not return the cached type"
    );
    Ok(cache)
}

fn render(image: &Image, new: u32) -> Result<Render> {
    let cache = without("event of a new picture", update_event_type(image)).unwrap_or(0);
    let patch = "[FLog::DataModelPatchConfigurer] [%s] Retrieving patch";
    let patch_lit = image.text(patch).unwrap_or(u32::MAX);
    let retrieve_fns = image.users(patch).unwrap_or_default();

    let (patch_preload_slot, patch_preload, patch_read, patch_rule) = without(
        "switch for loading patches",
        patch_preload(image, patch_lit, &retrieve_fns),
    )
    .unwrap_or_default();
    let patch_notes =
        without("notes on a loaded patch", patch_notes(image, patch_read[0])).unwrap_or_default();
    let patch_chunk = without("chunks of a model file", patch_chunk(image)).unwrap_or_default();
    let patch_text = without("shared script text", patch_text(image));
    let patch_tree = without("script tree in parts", patch_tree(image));
    let patch_check = without("check that waits", patch_check(image)).unwrap_or_default();
    let studio_text = without("shared interface texts", studio_text(image)).unwrap_or_default();
    let content = without("shared fonts", content(image)).unwrap_or_default();
    let mut pools = without("pools without room", pools(image)).unwrap_or_default();
    pools.atomic = without("instance pools", atomic_pool(image)).unwrap_or_default();
    pools.sound = without("sound pool without room", sound_pool(image)).unwrap_or_default();
    pools.room = [
        without("smaller statistics", digests(image)),
        without("smaller mouse buffer", raw_input(image)),
        without("smaller list of packets", packets(image)),
        without("space for startup settings", startup_cache(image)),
        without("physics cell blocks", cell_blocks(image)),
    ]
    .into_iter()
    .flatten()
    .flatten()
    .collect();
    pools.bitstreams = without("bitstreams on demand", bitstreams(image)).unwrap_or_default();
    pools.pairs = without("table of colliding pairs", pairs(image)).unwrap_or_default();
    pools.settings = without("text of the settings", settings_text(image)).unwrap_or_default();
    let unknown = without("unknown settings", unknown(image)).unwrap_or_default();
    let physics_steps =
        without("physics steps", physics_steps(image, unknown.lock)).unwrap_or_default();
    let (stm_stack_alloc, stm_stack_prologue) =
        without("stacks of fibers", image.stm_stack_alloc()).unwrap_or_default();
    let (stm_stack_lists, stm_take) = without(
        "unused stacks of fibers",
        image.stm_stack_lists(stm_stack_alloc),
    )
    .unwrap_or_default();
    let (sdl_init, sdl_init_sub) = (|| -> Option<(u32, u32)> {
        let text = "SDL_HIDAPI_MAC_HID_MANAGER_MAIN_LOOP";
        let lit = image.text(text).ok()?;
        let code = image.whole(image.user(text).ok()?).ok()?;
        let lea = code.iter().position(|i| {
            i.mnemonic() == Mnemonic::Lea
                && i.is_ip_rel_memory_operand()
                && i.ip_rel_memory_address() == u64::from(lit)
        })?;
        let call = code[lea + 1..].windows(2).find_map(|w| {
            (w[0].mnemonic() == Mnemonic::Mov
                && w[0].op0_register() == Register::ECX
                && w[0].op1_kind() == OpKind::Immediate32
                && w[0].immediate32() == 0x3000
                && w[1].mnemonic() == Mnemonic::Call
                && w[1].op0_kind() == OpKind::NearBranch64)
                .then(|| w[1].near_branch_target() as u32)
        })?;
        let stub = image.pe.derva_slice::<u8>(call, 14).ok()?;
        if stub[0] != 0xE9 || stub[5..14] != [0xCC; 9] {
            return None;
        }
        let rel = i32::from_le_bytes(stub[1..5].try_into().ok()?);
        let sub = call.wrapping_add(5).wrapping_add(rel as u32);
        Some((call, sub))
    })()
    .unwrap_or((0, 0));
    let mut rules = vec![
        format!(
            "update_event_type = int stored from QEvent::registerEventType in the one function referencing \"RenderViewUpdate\" -> {cache:#x}"
        ),
        patch_rule,
        format!(
            "patch_notes = the five calls of patch_read right behind `mov rcx, [loader + record]` -> {patch_notes:#x?}"
        ),
        format!(
            "patch_chunk = the user of \"Chunk size %u exceeds maximum %zu\" -> {patch_chunk:#x?}"
        ),
        format!(
            "stm_stack_alloc = {stm_stack_alloc:#x} (+{stm_stack_prologue}B prologue, sole VirtualProtect PAGE_READWRITE|PAGE_GUARD 0x104 caller)"
        ),
    ];
    if sdl_init != 0 {
        rules.push(format!(
            "sdl_init = call after mov ecx, 0x3000 following \"SDL_HIDAPI_MAC_HID_MANAGER_MAIN_LOOP\" -> {sdl_init:#x} -> {sdl_init_sub:#x}"
        ));
    }
    let plugin_button = without("switch for plugin buttons", plugin_button(image));
    if let Some([slot, action]) = &plugin_button {
        rules.push(format!(
            "plugin_button = the fifth virtual function of PluginToolbarButtonRelay -> {slot:#x}, its action at virtual +{action:#x}"
        ));
    }
    let throttle = without("stop of the picture", throttle(image)).unwrap_or_default();
    let test_start = without("start of a test", test_start(image)).unwrap_or_default();
    rules.push(format!(
        "test_start = the caller of the user of \"SetStudioIsRunMode\" -> {test_start:#x?}"
    ));
    let place_write = without("writer of a test's place", place_write(image)).unwrap_or_default();
    rules.push(format!(
        "place_write = two calls above \"</roblox>\", the one that stores four ids and a camera behind the text -> {place_write:#x?}"
    ));
    let place_stream = without(
        "chunks of a test's place",
        place_stream(image, place_write[0]),
    )
    .unwrap_or_default();
    rules.push(format!(
        "place_stream = the call of place_write for the text, what that calls that has \"Chunk %s is too large to serialize\", what loadPlaySoloServer calls with the table that leads to place_write, and the call in the user of \"FileHeader objects %u exceeds maximum for data size %zu\" of that of \"The file header is corrupted, unexpected signature: %s\" -> {place_stream:#x?}"
    ));
    rules.push(format!(
        "throttle = the third and fourth virtual functions of RenderThrottleModel -> {throttle:#x}"
    ));
    let closing = without("end of a DataModel", closing(image)).unwrap_or_default();
    rules.push(format!(
        "closing = the second virtual function of EngineContext, the third and fourth of DataModelManager, the state behind \"Drain\", and the caller of \"JobStart\" -> {closing:#x?}"
    ));
    let closing_wait = without("wait before the end", closing_wait(image)).unwrap_or_default();
    rules.push(format!(
        "closing_wait = what the second virtual function of EngineContext calls behind the lock, the lock that has a text for a blockingCall, and what lets go of it -> {closing_wait:#x?}"
    ));
    let replicator = without("a player's connection", replicator(image)).unwrap_or_default();
    rules.push(format!(
        "replicator = the 45th virtual function of ServerReplicator, the 9th of NetworkDisconnectCleanupJob, what that calls for a lost connection, and the pointer to the DataModel it takes hold of -> {replicator:#x?}"
    ));
    let saves = without("the end of saving", saves(image)).unwrap_or_default();
    rules.push(format!(
        "saves = the 9th virtual function of DataStoreJob, the service and the time in that job, and the three members by which it ends a wait -> {saves:#x?}"
    ));
    let close_place = without("ClosePlace", close_place(image)).unwrap_or_default();
    rules.push(format!(
        "close_place = the AssetDataModelManager assertion in ClosePlace and the task's stop token getter -> {close_place:#x?}"
    ));
    let settings_queue =
        without("queue of plugin settings", settings_queue(image)).unwrap_or_default();
    rules.push(format!(
        "settings_queue = what the user of \"UserSettingsQueue2\" calls with room for 32 -> {settings_queue:#x?}"
    ));
    let package_version =
        without("versions of a package", package_version(image)).unwrap_or_default();
    rules.push(format!(
        "package_version = the user of \"GoToRevisionError1\", the first it calls after that, and the callback of the user of \"SetPackageVersionError1\" that names NotAPackage -> {package_version:#x?}"
    ));
    let interface = without("Roblox's interface", interface(image)).unwrap_or_default();
    rules.push(format!(
        "interface = the user of \"HACK_DO_NOT_START_STARTER_SCRIPT\" -> {interface:#x?}"
    ));
    let task = without("tasks of the engine", task(image)).unwrap_or_default();
    rules.push(format!(
        "task = the user of \"Task initialized on non-fiber\", and what a launch reads and calls around a closure that comes to that -> {task:#x?}"
    ));
    let debugger_end = without("end of a debugger", debugger_end(image)).unwrap_or_default();
    rules.push(format!(
        "debugger_end = the 45th virtual function of RemoteDebuggerServer, and the last that one calls -> {debugger_end:#x?}"
    ));
    let test_ask = without("tests of plugins", test_ask(image)).unwrap_or_default();
    rules.push(format!(
        "test_ask = the user of \"a previous one is still in progress\", the field it compares first, the one it looks up what to start by, and the state that IsRunning compares -> {test_ask:#x?}"
    ));
    let test_post = without("test messages", test_post(image)).unwrap_or_default();
    rules.push(format!(
        "test_post = the move of the request after StudioTestService checks the edit DataModel -> {test_post:#x?}"
    ));
    let test_over = without("the end of plugins' tests", test_over(image)).unwrap_or_default();
    rules.push(format!(
        "test_over = the seventh virtual function of PlayTestExecutor, and the first field it compares -> {test_over:#x?}"
    ));
    let test_messages =
        without("messages of a test's server", test_messages(image)).unwrap_or_default();
    rules.push(format!(
        "test_messages = the vtable of ServerAndClientsTestExecutor, the slots of the only callers of what says \"Arg replied as\" and \"EndTestReceived\", and that of the user of \"{NO_CHILD}\" -> {test_messages:#x?}"
    ));
    let noted_models = without("models to stream", noted_models(image)).unwrap_or_default();
    rules.push(format!(
        "noted_models = the 7th and 8th slot of InstanceObjectManager, and what adds to the lists that its step goes through, called where one of them is called by the user of \"{MODE_CHANGED}\" -> {noted_models:#x?}"
    ));
    let new_document = without("documents of scripts", new_document(image)).unwrap_or_default();
    rules.push(format!(
        "new_document = the only one that makes a ScriptDocument -> {new_document:#x?}"
    ));
    let test_stop = without("the end of tests", test_stop(image)).unwrap_or_default();
    rules.push(format!(
        "test_stop = the user of \"{STOPS_TEST}\", and what the one that takes \"{TELEPORTS}\" has called at last, and the slot of the user of \"{STARTED}\" -> {test_stop:#x?}"
    ));
    let test_moves = without("teleports in a test", test_moves(image)).unwrap_or_default();
    rules.push(format!(
        "test_moves = the only one called by the user of \"{FETCHES}\" that also calls what takes \"{NO_PLACE}\" there, and that one -> {test_moves:#x?}"
    ));
    let debugger_heard = without("Studio's part of a debugger", debugger_heard(image));
    let debugger_heard = debugger_heard.unwrap_or_default();
    rules.push(format!(
        "debugger_heard = the user of \"Service provider changed\" -> {debugger_heard:#x?}"
    ));
    let debugger_signals = without("debugger signals", debugger_signals(image)).unwrap_or_default();
    let (vr_listener, vr_inline) = without(
        "VRService subscription",
        vr_listener(image, debugger_signals[3]),
    )
    .unwrap_or((Some(0), None));
    rules.push(format!(
        "debugger_signals = two subscriptions per debugger connection -> {debugger_signals:#x?}"
    ));
    let (ended, ended_erase, ended_tree) =
        without("lists of ended connections", ended(image)).unwrap_or_default();
    rules.push(format!(
        "ended = what MetaBreakpointManager, the other listener to its signals and ScriptCloneWatcher call when a connection ends, and what they insert and do not erase -> {ended:#x?}, {ended_erase:#x}, {ended_tree:#x?}"
    ));
    let sides = without("sides of the debugger's streams", sides(image)).unwrap_or_default();
    rules.push(format!(
        "sides = what calls what makes a MessageStreamDecorator, unless it has one -> {sides:#x?}"
    ));
    let stream_close = without("end of a stream", stream_close(image)).unwrap_or_default();
    rules.push(format!(
        "stream_close = the tenth virtual function of MemoryMessageStream, and what it calls first -> {stream_close:#x?}"
    ));
    let actions_end = without("end of bound actions", actions_end(image)).unwrap_or_default();
    rules.push(format!(
        "actions_end = the 45th virtual function of ContextActionService, and what is registered as UnbindAllActions -> {actions_end:#x?}"
    ));
    let core_actions = without("end of core actions", core_actions(image)).unwrap_or_default();
    rules.push(format!(
        "core_actions = the bindings, vector, name copy and call of UnbindCoreAction -> {core_actions:#x?}"
    ));
    let pins = without("signs that hold their part", pins(image)).unwrap_or_default();
    rules.push(format!(
        "pins = the 60th virtual function of SurfaceGui, AdGui and UIDragDetector, and the shared pointers that the first renews and that BoundingUI and ReferenceUIInstance read -> {pins:#x?}"
    ));
    let (ribbon_models, ribbon_by_id) =
        without("ribbon models", ribbon_models(image)).unwrap_or_default();
    rules.push(format!(
        "ribbon_models = plugin ribbon registration and removal -> {ribbon_models:#x?}, by ID at {ribbon_by_id:#x}"
    ));
    let button_states = without("button states", button_states(image)).unwrap_or_default();
    rules.push(format!(
        "button_states = toolbar state by DataModel -> {button_states:#x?}"
    ));
    let mem_signals = without("MemStorage signals", mem_signals(image)).unwrap_or_default();
    let mem_headers = without("MemStorage headers", mem_headers(image)).unwrap_or_default();
    rules.push(format!(
        "mem_signals = storage, guard and erase -> {mem_signals:#x?}, headers -> {mem_headers:#x?}"
    ));
    let expired_timer = without("expired timer", expired_timer(image)).unwrap_or_default();
    rules.push(format!(
        "expired_timer = ModerationService destructor and SimpleTimer cleanup -> {expired_timer:#x?}"
    ));
    let arena_writers = without("arena writer", arena_writers(image)).unwrap_or_default();
    let storage_writer =
        without("JSON output", storage_writer(image, arena_writers[0])).unwrap_or_default();
    rules.push(format!(
        "arena_writers = both JSON writer vtables and delete -> {arena_writers:#x?}, LocalStorage constructor call -> {storage_writer:#x}"
    ));
    let add_task = without("grid size task", add_task(image)).unwrap_or_default();
    rules.push(format!(
        "add_task = AssetDataModelManager's third slot appends a DataModelTask -> {add_task:#x?}"
    ));
    let removed = without("records of removed objects", removed(image)).unwrap_or_default();
    rules.push(format!(
        "removed = the users of the texts of StudioDataModelProxy on a removed child and a forgotten one -> {removed:#x?}"
    ));
    let child_added =
        without("records of objects nobody asked for", child_added(image)).unwrap_or_default();
    rules.push(format!(
        "child_added = the second call of the user of StudioDataModelProxy's text on an added child, and what its getter of children compares -> {child_added:#x?}"
    ));
    let job_steps = without("steps of an engine that wakes", job_steps(image));
    if let Some(slots) = &job_steps {
        rules.push(format!(
            "job_steps = the ninth virtual functions of HeartbeatTask, PreRenderJob and RenderJob -> {slots:#x?}"
        ));
    }
    let physics_job = without(
        "physics job",
        timed_job(image, ".?AVPhysicsJob@RBX@@")
            .and_then(|(slot, step)| Ok([slot, job_model(image, step)?])),
    );
    let world_step = without("steps of a WorldModel that is gone", world_step(image));
    if let Some(rule) = &world_step {
        rules.push(format!(
            "world_step = the slot of WorldModel's user of \"WorldModel stepped outside of DataModel.\", and whom it asks for the DataModel -> {rule:#x?}"
        ));
    }
    let beat = without("steps for listeners alone", beat(image));
    if let Some(rule) = &beat {
        rules.push(format!(
            "beat = what PreRenderJob's step calls with the text \"PreRender\", what that calls in three places, their prologues, and what HeartbeatTask's step takes hold of -> {rule:#x?}"
        ));
    }
    let (layout_owner, layout_fields) =
        without("GUI layout owners", layout_owner(image)).unwrap_or_default();
    Ok(Render {
        fixed: BTreeMap::new(),
        update_event_type: cache,
        patch_preload_slot,
        patch_preload,
        patch_read,
        patch_notes,
        patch_chunk,
        patch_text,
        patch_tree,
        studio_text,
        content,
        pools,
        unknown,
        gui_events: without("GUI events", gui_events(image)).unwrap_or_default(),
        open_history: without("an empty history at open", open_history(image)).unwrap_or_default(),
        patch_check,
        test_start,
        place_write,
        place_stream,
        place_numbers: without("place numbers", place_numbers(image)).unwrap_or_default(),
        throttle,
        closing,
        closing_wait,
        replicator,
        saves,
        close_place,
        settings_queue,
        package_version,
        interface,
        task,
        debugger_end,
        debugger_heard,
        debugger_signals,
        debugger_pause: without(
            "debugger pause",
            debugger_pause(image, world_step.unwrap_or_default()[1]),
        )
        .unwrap_or_default(),
        vr_listener,
        vr_inline,
        ended,
        ended_erase,
        ended_tree,
        sides,
        stream_close,
        actions_end,
        core_actions,
        pins,
        ribbon_models,
        ribbon_by_id,
        button_states,
        action_states: without(
            "plugin action states",
            action_states(image, button_states[3]),
        )
        .unwrap_or_default(),
        mem_signals,
        mem_headers,
        intern_tables: without("interned values", intern_tables(image)).unwrap_or_default(),
        product_answer: without("product answers", product_answer(image)).unwrap_or_default(),
        texture_packs: without("texture packs", texture_packs(image, mem_signals[2]))
            .unwrap_or_default(),
        pack_replies: without("texture pack replies", pack_replies(image)).unwrap_or_default(),
        picture_retry: without("picture retries", picture_retry(image)).unwrap_or_default(),
        expired_timer,
        arena_writers,
        storage_writer,
        add_task,
        removed,
        child_added,
        test_ask,
        test_post,
        test_over,
        test_messages,
        noted_models,
        new_document,
        test_stop,
        test_moves,
        stm_stack_alloc,
        stm_stack_prologue,
        stm_stack_lists,
        stm_take,
        sdl_init,
        sdl_init_sub,
        plugin_button: plugin_button.unwrap_or_default(),
        beat: beat.unwrap_or_default(),
        job_steps: job_steps.unwrap_or_default(),
        physics_job: physics_job.unwrap_or_default(),
        world_step: world_step.unwrap_or_default(),
        profiler: Profiler::default(),
        style_parts: without("style selector parts", style_parts(image)).unwrap_or_default(),
        cut_rows: without("rows of a cut text", cut_rows(image)).unwrap_or_default(),
        nesting: Default::default(),
        drag_changes: Default::default(),
        path_cost: without("path cost comparison", path_cost(image)).unwrap_or_default(),
        scripted_step: without("scripted physics step", scripted_step(image)).unwrap_or_default(),
        given_bytes: without("size of a model in memory", given_bytes(image)).unwrap_or_default(),
        sweep_part: without("sweep positions", sweep_part(image)).unwrap_or_default(),
        joint_pose: without("IK joint pose", joint_pose(image)).unwrap_or_default(),
        component_check: without("union component check", component_check(image))
            .unwrap_or_default(),
        collision_shape: without("precise collision grid", collision_shape(image))
            .unwrap_or_default(),
        history_steps: without("undo, redo and cancelled recordings", history_steps(image))
            .unwrap_or_default(),
        layout_checks: without("GUI layout callbacks", layout_checks(image)).unwrap_or_default(),
        layout_parent: [0; 2],
        samples: without("decoded sample sharing", samples(image)).unwrap_or_default(),
        vorbis: without("Vorbis decode tables", vorbis(image)).unwrap_or_default(),
        layout_owner,
        layout_fields,
        reference_properties: without(
            "replicated reference properties",
            reference_properties(image),
        )
        .unwrap_or_default(),
        instance_casts: without("casts of new descendants", instance_casts(image))
            .unwrap_or_default(),
        fit_runs: without("text fit", text::runs(image)).unwrap_or_default(),
        shaping: without(
            "glyph cache",
            text::shaping(image, beat.unwrap_or_default()[0]),
        )
        .unwrap_or_default(),
        mip_levels: without("texture levels", mip_levels(image)).unwrap_or_default(),
        join_tasks: without("first snapshot workers", join_tasks(image)).unwrap_or_default(),
        shared_strings: without("empty shared string", shared_strings(image)).unwrap_or_default(),
        terrain_queue: without("terrain packet queues", terrain_queue(image)).unwrap_or_default(),
        terrain_length: without("terrain packet size", terrain_length(image)).unwrap_or_default(),
        terrain_grid: without(
            "terrain grid",
            terrain_grid(image).context("different row allocation"),
        )
        .unwrap_or_default(),
        terrain_write: without(
            "terrain encoder",
            terrain_write(image).context("different row loop"),
        )
        .unwrap_or_default(),
        count_flag: whole_call(image, "count_flag", new),
        kept: KEPT.map(|name| whole_call(image, name, new)),
        kept_calls: KEPT_CALLS.map(|(name, line)| {
            let call = kept::site(image, name, line, new);
            without(name, call).unwrap_or_default()
        }),
        hulls: without("convex hulls", hulls(image)).unwrap_or_default(),
        shared_hulls: without("shared hulls", shared_hulls(image)).unwrap_or_default(),
        move_calls: [0; 6],
        event_calls: [0; 12],
        checked_methods: [[0; 2]; 6],
        checked_calls: checked_calls(image),
        property_calls: without("parallel property changes", property_calls(image))
            .unwrap_or_default(),
        child_signal: 0,
        terrain_contacts: without("terrain contacts", terrain_contacts(image)).unwrap_or_default(),
        style_link: without("style link", style_link(image)).unwrap_or_default(),
        animation_track: without("animation track", animation_track(image)).unwrap_or_default(),
        voice_speed: without("voice pitch", voice_speed(image)).unwrap_or_default(),
        object_checks: [[0; 2]; 6],
        humanoid_workspace: 0,
        materials: [0; 17],
        pack_shift: 0,
        physics_steps,
        table_row: without("table row", table_row(image)).unwrap_or_default(),
        union_uploads: without("union uploads", union_uploads(image)).unwrap_or_default(),
        drag_detectors: [
            without(
                "part drag",
                drag_detector(image, "drag.part", 0x4c4, 0x6c5, 0x3d0),
            )
            .unwrap_or_default(),
            without(
                "UI drag",
                drag_detector(image, "drag.ui", 0x49c, 0x55f, 0x1f0),
            )
            .unwrap_or_default(),
        ],
        drag_turn: without("a UI drag without reference", drag_turn(image)).unwrap_or_default(),
        redirect_cache: without("HTTP redirect cache", redirect_cache(image, new))
            .unwrap_or_default(),
        primitive_alloc: without("part primitives", primitive_alloc(image, new)),
        touch_clock: [0; 7],
        start_counters: [0; 2],
        counters_answered: [0; 2],
        user_agent: [0; 4],
        shapes: [0; 10],
        theme: [0; 2],
        join_enum: 0,
        camera_keys: [0; 2],
        view_border: 0,
        view_cursor: without("mouse icons of the 3D view", image.known("view_cursor"))
            .map_or(0, |f| f.at),
        diagnostics_view: without("Diagnostics tree", diagnostics_view(image)).unwrap_or_default(),
        lighting_result: without("Lighting migration", lighting_result(image)).unwrap_or_default(),
        push_arguments: [0; 2],
        place_tasks: [0; 2],
        file_watch: [0; 2],
        patch_build: [0; 3],
        move_end: [0; 3],
        settings: Settings::default(),
        headless: headless(image),
        rules,
    })
}

/// `DataModelPatchConfigurer::retrievePatch` checks `this->preloadEnabled` right after logging
/// "Retrieving patch". Its virtual setter copies the first byte of the config to that field.
/// Other classes can have a byte at the same offset.
fn patch_preload(
    image: &Image,
    patch_lit: u32,
    retrieve_fns: &[u32],
) -> Result<(u32, u32, [u32; 4], String)> {
    ensure!(
        retrieve_fns.len() == 1,
        "{} functions reference Retrieving patch",
        retrieve_fns.len()
    );
    let retrieve = retrieve_fns[0];
    let rcode = image.decode(retrieve)?;
    let log_at = rcode
        .iter()
        .position(|i| {
            i.mnemonic() == Mnemonic::Lea
                && i.is_ip_rel_memory_operand()
                && i.ip_rel_memory_address() == u64::from(patch_lit)
        })
        .with_context(|| format!("{retrieve:#x} lacks Retrieving patch lea"))?;
    let check = rcode[log_at + 1..]
        .windows(2)
        .find(|w| {
            w[0].code() == Code::Cmp_rm8_imm8
                && w[0].memory_base() != Register::None
                && w[0].memory_index() == Register::None
                && w[0].immediate8() == 0
        })
        .with_context(|| format!("{retrieve:#x} lacks preloadEnabled check"))?;
    let preload_off = check[0].memory_displacement64();
    // Without a preload: lock(this->mutex); this->loader->getCachedPatch(&out, this->config).
    let own: Vec<_> = (rcode.iter())
        .skip_while(|i| i.ip() != check[1].near_branch_target())
        .collect();
    let mut calls = (0..own.len()).filter(|&i| own[i].is_call_near());
    let (Some(lock), Some(read)) = (calls.next(), calls.next()) else {
        bail!("{retrieve:#x} reads no patch itself");
    };
    let fields: Vec<u32> = (own[lock..read].iter())
        .filter(|i| i.code() == Code::Mov_r64_rm64 && i.memory_base() == check[0].memory_base())
        .map(|i| i.memory_displacement32())
        .collect();
    let (&loader, pair) = fields.split_first().context("no patch loader")?;
    let config = shared_field(pair).context("the config is no shared_ptr")?;
    let read = own[read].near_branch_target() as u32;
    let patch_preload_slot = image.class(".?AVDataModelPatchConfigurer@RBX@@")? + 2 * 8;
    let patch_preload = (*image.pe.derva::<u64>(patch_preload_slot)? - image.base) as u32;
    ensure!(
        image.whole(patch_preload)?.windows(2).any(|w| {
            w[0].code() == Code::Movzx_r32_rm8
                && w[0].memory_base() == Register::RDX
                && w[0].memory_displacement64() == 0
                && w[0].op0_register() == Register::EAX
                && w[1].code() == Code::Mov_rm8_r8
                && w[1].op1_register() == Register::AL
                && w[1].memory_base() == Register::RCX
                && w[1].memory_displacement64() == preload_off
        }),
        "the configurer does not set preloadEnabled +{preload_off:#x}"
    );
    let rule = format!(
        "patch_preload_slot = DataModelPatchConfigurer slot {patch_preload_slot:#x} holding {patch_preload:#x} (copies preloadEnabled +{preload_off:#x} checked by retrievePatch {retrieve:#x}); patch_read = the second call behind that check -> {read:#x}, its loader +{loader:#x} and config +{config:#x}"
    );
    let read = [read, prologue(image, read)?.into(), loader, config];
    Ok((patch_preload_slot, patch_preload, read, rule))
}

/// A shared_ptr copy reads the control block to increment the reference count,
/// then copies both pointers, in either order.
fn shared_field(offsets: &[u32]) -> Option<u32> {
    let &[control, a, b] = offsets else {
        return None;
    };
    (control == a.max(b) && control == a.min(b) + 8).then_some(a.min(b))
}

/// See `Render::patch_notes`.
fn patch_notes(image: &Image, read: u32) -> Result<[u32; 5]> {
    ensure!(read != 0, "nothing reads a patch");
    let mut at = FxHashMap::<_, Vec<u32>>::default();
    for w in image.whole(read)?.windows(2) {
        let base = w[0].memory_base();
        if w[0].code() == Code::Mov_r64_rm64
            && w[0].op0_register() == Register::RCX
            && w[0].memory_index() == Register::None
            && !matches!(base, Register::None | Register::RIP | Register::RSP)
            && w[1].is_call_near()
        {
            let field = (base, w[0].memory_displacement64());
            at.entry(field).or_default().push(w[1].ip() as u32);
        }
    }
    let mut records = at.into_values().filter_map(|calls| calls.try_into().ok());
    match (records.next(), records.next()) {
        (Some(calls), None) => Ok(calls),
        _ => bail!("{read:#x} has no one record with five notes"),
    }
}

fn patch_chunk(image: &Image) -> Result<[u32; 2]> {
    let read = image.user("Chunk size %u exceeds maximum %zu")?;
    Ok([read, prologue(image, read)?.into()])
}

/// See `Render::studio_text`. Of what makes a translator calls, only what reads the table has no
/// other caller. `translate` is the twelfth virtual function of a `QTranslator`.
fn studio_text(image: &Image) -> Result<[u32; 3]> {
    let maker =
        image.user("[FLog::StudioTranslator] StudioTranslator::StudioTranslator(%p) - %p")?;
    let mut calls = image.calls(maker)?;
    calls.sort_unstable();
    calls.dedup();
    let callers = image.scan(&calls, Mnemonic::Call)?;
    let mut own = (calls.iter().zip(callers)).filter(|(_, by)| by.iter().all(|&f| f == maker));
    let (Some((&load, _)), None) = (own.next(), own.next()) else {
        bail!("{maker:#x} does not begin to read a table in one place");
    };
    let slot = image.class(".?AVStudioTranslator@@")? + 8 * 11;
    Ok([load, prologue(image, load)?.into(), slot])
}

/// See `Render::content`. The reader opens the file and hands it to the function that reads it. Among
/// what these three call, one makes the kind of buffer that has a function of its own to free it.
fn content(image: &Image) -> Result<[u32; 2]> {
    let kind = image.class(".?AU?$ReadOnlySharedBufferImpl@P6AXPEAX_K@Z@RBX@@")?;
    let makers = image.users_of(kind)?;
    let slot = image.class(".?AVAssetReaderImpl@RBX@@")? + 8 * 2;
    let mut calls = vec![(*image.pe.derva::<u64>(slot)? - image.base) as u32];
    for _ in 0..3 {
        let next = calls.iter().map(|&f| image.calls(f));
        calls = next.collect::<Result<Vec<_>>>()?.concat();
    }
    calls.retain(|f| makers.contains(f));
    let [make] = calls[..] else {
        bail!("a file's buffer is made in {} places", calls.len());
    };
    Ok([slot, make])
}

/// CacheResult updates the redirect through a wrapper that normalizes the key. Under
/// the cache lock the writer finds or adds a node, then copies the destination with
/// the same string constructor as the log. Only the allocations can switch heaps.
fn redirect_cache(image: &Image, new: u32) -> Result<[u32; 3]> {
    let update = image.user("[DFLog::HttpTrace] Succeeded CacheResult::updateCache(%p, %s)")?;
    let text = image.nth_call(image.known("calls.line")?.line(0x35)?, 0)?;
    let mut found = Vec::new();
    for call in image.whole(update)?.iter().filter(|i| i.is_call_near()) {
        let Ok(write) = image.nth_call(call.near_branch_target() as u32, 1) else {
            continue;
        };
        let [value] = image.calls_of(write, text)?[..] else {
            continue;
        };
        let entry = image.nth_call(write, 1)?;
        // The key is copied to a temporary, then into the newly allocated node.
        let [_, _, copy, allocate, store, ..] = image.calls(entry)?[..] else {
            continue;
        };
        if allocate != new || copy != store {
            continue;
        }
        let [node] = image.calls_of(entry, new)?[..] else {
            continue;
        };
        let [_, key] = image.calls_of(entry, copy)?[..] else {
            continue;
        };
        found.push([node, key, value]);
    }
    let [sites] = found[..] else {
        bail!("expected a single redirect writer, got {}", found.len());
    };
    Ok(sites)
}

/// The primitive survives anchoring. Its temporary body uses the same allocator size class.
fn primitive_alloc(image: &Image, new: u32) -> Result<u32> {
    let part = image.user("[FLog::PartInstanceLifetime] BasePart created: %p, primitive: %p")?;
    let code = image.whole(part)?;
    let mut calls = code.windows(2).filter(|w| {
        w[0].code() == Code::Mov_r32_imm32
            && w[0].op0_register() == Register::ECX
            && w[0].immediate32() == 648
            && w[1].is_call_near()
            && w[1].near_branch_target() == u64::from(new)
    });
    let at = calls.next().context("no primitive allocation")?[1].ip32();
    ensure!(calls.next().is_none(), "multiple primitive allocations");
    Ok(at)
}

/// Dispatch by the part's kind at +0x91. Kind 3 passes the styles and the
/// current selector to the only path that assumes the next part has a class.
fn style_parts(image: &Image) -> Result<u32> {
    let dispatch = AhoCorasick::new([b"\x48\x69\xc8\xb8\0\0\0\x48\x03\x0a\x0f\xb6\x91\x91\0\0\0\
        \x85\xd2\x74\x2e\x83\xea\x01\x74\x23\x83\xfa\x02\x75\x31\x48\x8b\xd7\x49\x8b\xca\xe8"])?;
    let mut site = None;
    for (lo, code) in crate::pe::code(image.pe) {
        for hit in dispatch.find_iter(code) {
            let at = hit.end() - 1;
            ensure!(
                site.is_none() && at + 5 <= code.len(),
                "ambiguous style selector"
            );
            let target = crate::pe::rel(code, at, lo, 5);
            let body = image.whole(target)?;
            // Check every field the guard reads: the next index, vector, count,
            // stride and class pointer. The compiler chooses different registers.
            let field = |i: &Instruction, base, offset| {
                i.memory_base() == base && i.memory_displacement32() == offset
            };
            let parts = body
                .windows(3)
                .find(|w| {
                    w[0].code() == Code::Movzx_r32_rm8
                        && field(&w[0], Register::RDX, 0x18)
                        && w[1].code() == Code::Mov_r64_rm64
                        && field(&w[1], Register::RDX, 0)
                        && w[2].code() == Code::Cmp_r32_rm32
                        && field(&w[2], w[1].op0_register(), 8)
                })
                .context("different style selector")?[1]
                .op0_register();
            ensure!(
                body.windows(3).any(|w| {
                    w[0].code() == Code::Imul_r64_rm64_imm32
                        && w[0].immediate32() == 0xb8
                        && w[1].code() == Code::Add_r64_rm64
                        && field(&w[1], parts, 0)
                        && w[1].op0_register() == w[0].op0_register()
                        && w[2].code() == Code::Mov_r64_rm64
                        && field(&w[2], w[1].op0_register(), 0x88)
                }),
                "different style selector class"
            );
            site = Some(lo + at as u32);
        }
    }
    site.context("no style selector")
}

const LAYOUT_LINK: &str = "Attempted to make a LayoutNode an ancestor of itself";

fn layout_checks(image: &Image) -> Result<[[u32; 2]; 3]> {
    use Register::{R8D, R9L, RCX, RDX};
    let layout = image.user("Context=%s Cause=%s Root=%s Relayouts=%d Updates=%d Resizes=%d")?;
    let body = image.whole(layout)?;
    ensure!(
        [RCX, RDX, R8D, R9L]
            .iter()
            .all(|&r| body.iter().take(24).any(|i| i.op1_register() == r)),
        "different layout arguments"
    );
    // Both branches take a copy of the page, then notify listeners.
    // Each callee drops that copy after sending its signal.
    let pages = image.method(image.class(".?AVLayoutPage@RBX@@")?, 15)?;
    let mut events = Vec::new();
    for w in image.whole(pages)?.windows(3) {
        if w[0].mnemonic() != Mnemonic::Lea
            || w[0].op0_register() != RDX
            || w[1].op0_register() != RCX
            || !w[2].is_call_near()
        {
            continue;
        }
        let at = w[2].near_branch_target() as u32;
        let body = image.whole(at)?;
        if image.callers(at)? == [pages]
            && [8, 16].iter().all(|&d| {
                body.iter().take(28).any(|i| {
                    i.code() == Code::Mov_r64_rm64
                        && i.memory_base() == RCX
                        && i.memory_displacement32() == d
                })
            })
            && body
                .iter()
                .rev()
                .take(35)
                .any(|i| i.mnemonic() == Mnemonic::Xadd && i.memory_displacement32() == 8)
        {
            events.push(at);
        }
    }
    let [enter, leave] = events[..] else {
        bail!("different page references")
    };
    let calls = image.calls(enter)?;
    ensure!(
        enter != leave && calls.len() == 2 && calls == image.calls(leave)?,
        "different page notifications"
    );
    let method = |at| anyhow::Ok([at, prologue(image, at)?.into()]);
    Ok([method(layout)?, method(enter)?, method(leave)?])
}

fn layout_owner(image: &Image) -> Result<([u32; 8], Option<[u32; 3]>)> {
    use Register::{RAX, RCX, RDX};
    let gui = image.class(".?AVGuiBase2d@RBX@@")?;
    let layer = image.class(".?AVGuiLayerCollector@RBX@@")?;
    let link = image.user(LAYOUT_LINK)?;
    let mut owners = (0..128)
        .map_while(|slot| Some((slot, image.method(gui, slot).ok()?)))
        .filter_map(|(slot, lookup)| {
            let update = image.nth_call(lookup, 5).ok()?;
            (image.calls_of(update, link).ok()?.len() == 2).then_some((slot, lookup, update))
        });
    let (Some((slot, lookup, update)), None) = (owners.next(), owners.next()) else {
        bail!("no single GUI parent lookup")
    };
    let empty = image.method(layer, slot)?;
    let default = image.method(image.class(".?AVLayoutDefault@RBX@@")?, 4)?;
    let [gui, list, _, _, base, ..] = image.calls(lookup)?[..] else {
        bail!("incomplete GUI parent lookup")
    };
    let set = image.nth_call(update, 0)?;
    let [a, b] = image.calls_of(update, set)?[..] else {
        bail!("expected two GUI owner calls")
    };
    let has = |body: &[Instruction], code, reg, at| {
        body.iter()
            .any(|i| i.code() == code && i.memory_base() == reg && i.memory_displacement32() == at)
    };
    let loads = |at, reg, fields: &[u32]| -> Result<bool> {
        let body = image.whole(at)?;
        Ok(fields
            .iter()
            .all(|&d| has(&body, Code::Mov_r64_rm64, reg, d)))
    };
    // Both calls set the owner from the Instance weak pointer. The setter's
    // first unwind range ends before it writes either word.
    let setter = image.pieces(set)?;
    // The setter may take the two words of the weak pointer inline.
    let weak = [8, 16]
        .into_iter()
        .all(|d| has(&setter, Code::Mov_r64_rm64, RDX, d))
        || setter
            .iter()
            .find(|i| i.is_call_near())
            .is_some_and(|i| loads(i.near_branch_target() as u32, RDX, &[8, 16]).unwrap_or(false));
    let writes = |body: &[Instruction], fields: &[u32]| {
        body.iter().any(|i| {
            i.code() == Code::Mov_rm64_r64
                && i.memory_displacement32() == fields[0]
                && fields
                    .iter()
                    .all(|&d| has(body, Code::Mov_rm64_r64, i.memory_base(), d))
        })
    };
    let body = image.whole(update)?;
    let node = body
        .windows(2)
        .find(|w| w[1].ip32() == a && w[0].code() == Code::Mov_r64_rm64)
        .context("no layout node")?[0]
        .memory_displacement32();
    // GuiObject's local layout moves with its GuiBase2d node.
    let local = node
        .checked_add(0x638 - 0x1c0)
        .context("invalid layout node")?;
    ensure!(
        image.nth_call(update, 1)? == gui
            && image.nth_call(update, 2)? == list
            && body
                .windows(2)
                .filter(|w| {
                    w[1].is_call_near()
                        && w[1].near_branch_target() as u32 == set
                        && w[0].op0_register() == RCX
                        && w[0].memory_displacement32() == node
                })
                .count()
                == 2
            && weak
            && writes(&setter, &[0x68, 0x70, 0x80])
            && setter
                .windows(2)
                .any(|w| w[0].memory_displacement32() == 0x80
                    && w[1].code() == Code::Mov_rm8_imm8
                    && w[1].memory_base() == w[0].memory_base()
                    && w[1].memory_displacement32() == 0x88
                    && w[1].immediate8() == 1),
        "different GUI layout owner"
    );
    // Ancestor walks also use the class interval, the parent's node, the
    // local layout, and the node's two-word parent link.
    let parent = image.whole(lookup)?;
    ensure!(
        has(&parent, Code::Mov_r64_rm64, RCX, 0x18)
            && [0x1c0, 0x1c2]
                .iter()
                .all(|&at| has(&parent, Code::Movzx_r32_rm16, RAX, at))
            && parent.iter().any(|i| i.code() == Code::Mov_r64_rm64
                && i.memory_displacement32() == 0x60
                && i.memory_base() == i.op0_register())
            && loads(list, RCX, &[local - 8, local])?
            && writes(&image.whole(link)?, &[0x58, 0x60])
            && writes(&image.whole(empty)?, &[0, 8])
            && image
                .whole(default)?
                .iter()
                .any(|i| i.code() == Code::Mov_r32_imm32
                    && i.op0_register() == Register::EAX
                    && i.immediate32() == 1),
        "different GUI layout parent"
    );
    let fields = [slot, node, local];
    Ok((
        [
            a,
            b,
            image.only_call(lookup, update)?,
            gui,
            base,
            default,
            empty,
            lookup,
        ],
        (fields != [111, 0x1c0, 0x638]).then_some(fields),
    ))
}

fn reference_properties(image: &Image) -> Result<[u32; 7]> {
    use Register::{EDX, R8, RAX, RCX, RDX};
    let send = image.user("[DFLog::ModelCompleteServer]    child %s(%s) replicates=%d")?;
    // The child log can be outlined into a helper of the sender.
    let send = match image.callers(send)?[..] {
        [parent] => parent,
        _ => send,
    };
    let near = |i: &Instruction| i.near_branch_target() as u32;
    let field = |i: &Instruction, base, offset| {
        i.memory_base() == base && i.memory_displacement32() == offset
    };
    let mut found = Vec::new();
    for call in image.whole(send)?.iter().filter(|i| i.is_call_near()) {
        let body = image.whole(near(call))?;
        // Both loops start with the class's property list and compare its
        // iterator with the end iterator made by passing a null list.
        let starts: Vec<_> = body
            .windows(6)
            .filter(|w| {
                w[0].mnemonic() == Mnemonic::Add
                    && w[0].op0_register() == RDX
                    && w[0].try_immediate(1).ok() == Some(40)
                    && w[2].is_call_near()
                    && w[5].is_call_near()
                    && near(&w[2]) == near(&w[5])
                    && w[3].mnemonic() == Mnemonic::Xor
                    && w[3].op0_register() == EDX
                    && w[3].op1_register() == EDX
            })
            .map(|w| w[2])
            .collect();
        let [a, b] = starts[..] else { continue };
        let calls: Vec<_> = body.iter().filter(|i| i.is_call_near()).collect();
        let walk = |at: Instruction| -> Result<[u32; 4]> {
            let pos = calls.partition_point(|i| i.ip() < at.ip());
            let steps = calls
                .get(pos..pos + 5)
                .context("incomplete property walk")?;
            Ok([
                near(steps[0]),
                near(steps[2]),
                near(steps[3]),
                near(steps[4]),
            ])
        };
        let pair = walk(a)?;
        ensure!(walk(b)? == pair, "different property walks");
        let [first, _, get, check] = pair;
        let cursor = image.nth_call(first, 0)?;
        let mut steps = Vec::new();
        for f in image.callers(cursor)? {
            if f != first
                && calls.iter().filter(|i| near(i) == f).count() == 2
                && image
                    .whole(f)?
                    .iter()
                    .any(|i| i.mnemonic() == Mnemonic::Inc && field(i, RCX, 0))
            {
                steps.push(f);
            }
        }
        let [next] = steps[..] else {
            bail!("no unique property step")
        };
        // A flat table has two-word entries, their count, and a byte
        // discriminant. Check both the iterator and the reference test.
        let advance = image.whole(cursor)?;
        let init = image.whole(first)?;
        let read = image.whole(get)?;
        let property = image.whole(check)?;
        let writes: Vec<_> = init
            .iter()
            .filter(|i| i.code() == Code::Mov_rm64_r64 && i.memory_base() == RCX)
            .map(Instruction::memory_displacement32)
            .collect();
        ensure!(writes == [16, 0, 8], "different property cursor");
        ensure!(
            [32, 64]
                .iter()
                .all(|&at| advance.iter().any(|i| field(i, RAX, at)))
                && advance.iter().any(|i| field(i, RDX, 16))
                && read.iter().any(|i| field(i, RCX, 16))
                && [24, 64]
                    .iter()
                    .all(|&at| read.iter().any(|i| field(i, RAX, at)))
                && read.iter().any(|i| i.mnemonic() == Mnemonic::Add
                    && i.op0_register() == RCX
                    && i.op1_register() == RCX)
                && property
                    .iter()
                    .any(|i| field(i, R8, 0x70) && i.op0_register() == RAX)
                && property.iter().any(|i| field(i, RAX, 0x37)
                    && i.code() == Code::Cmp_rm8_imm8
                    && i.immediate8() == 0),
            "different reference descriptor or iterator"
        );
        found.push([a.ip32(), b.ip32(), get, next]);
    }
    let [[a, b, get, next]] = found[..] else {
        bail!("no unique reference walks")
    };
    let data = image
        .pe
        .section_headers()
        .iter()
        .find(|s| s.Name == *b".data\0\0\0")
        .context("no static data")?;
    let begin = data.VirtualAddress;
    Ok([
        a,
        b,
        get,
        next,
        flag(image, "EnableObjectReplication")?,
        begin,
        begin
            + data
                .VirtualSize
                .next_multiple_of(image.pe.nt_headers().OptionalHeader.SectionAlignment),
    ])
}

fn instance_casts(image: &Image) -> Result<([u32; 9], [u32; 7])> {
    use Register::{EDX, R8, R9, RSP};
    let descriptor = |name| anyhow::Ok(image.text(&format!(".?AV{name}@RBX@@"))? - 16);
    let instance = descriptor("Instance")?;
    let adorn = descriptor("IAdornable")?;
    let modify = descriptor("IModelModifier")?;
    let cast = image.import_slot("VCRUNTIME140.dll", "__RTDynamicCast")?;
    let site = |name, slot, kind| -> Result<u32> {
        let method = image.method(image.vftable(descriptor(name)?)?, slot)?;
        let code = image.whole(method)?;
        let mut calls = code.windows(8).filter_map(|w| {
            let call = w[7];
            let arg = |reg, class| {
                w[..7].iter().any(|i| {
                    i.code() == Code::Lea_r64_m
                        && i.op0_register() == reg
                        && i.is_ip_rel_memory_operand()
                        && i.ip_rel_memory_address() == u64::from(class)
                })
            };
            if !call.is_call_near()
                || !arg(R8, instance)
                || !arg(R9, kind)
                || !w[..7].iter().any(|i| {
                    i.mnemonic() == Mnemonic::Xor
                        && i.op0_register() == EDX
                        && i.op1_register() == EDX
                })
                || !w[..7].iter().any(|i| {
                    i.code() == Code::Mov_rm32_imm32
                        && i.memory_base() == RSP
                        && i.memory_displacement32() == 32
                        && i.immediate32() == 0
                })
            {
                return None;
            }
            let thunk = *image
                .pieces_in(call.near_branch_target() as u32, 6)
                .ok()?
                .first()?;
            (thunk.mnemonic() == Mnemonic::Jmp
                && thunk.is_ip_rel_memory_operand()
                && thunk.ip_rel_memory_address() == u64::from(cast))
            .then_some(call.ip32())
        });
        let at = calls.next().context("missing descendant cast")?;
        ensure!(calls.next().is_none(), "ambiguous descendant cast");
        Ok(at)
    };
    let mut sites = [0; 9];
    sites[0] = site("Workspace", 61, adorn)?;
    sites[1] = site("WorldRoot", 63, modify)?;
    // Read the complete object's base class descriptors. Only one public,
    // nonvirtual Instance at zero and one IAdornable can use this shortcut.
    let classes = [
        "Part",
        "MeshPart",
        "UnionOperation",
        "Wedge@PART",
        "Weld",
        "ManualWeld",
        "ModelInstance",
    ];
    let mut offsets = [0; 7];
    let word = |at| image.pe.derva_copy::<u32>(at);
    for (n, name) in classes.into_iter().enumerate() {
        let table = image.vftable(descriptor(name)?)?;
        sites[n + 2] = table;
        let locator = image
            .pointer(table - 8)
            .context("no complete object locator")?;
        let hierarchy = word(locator + 16)?;
        let bases = image
            .pe
            .derva_slice::<u32>(word(hierarchy + 12)?, word(hierarchy + 8)? as usize)?;
        let mut primary = false;
        for &base in bases {
            let ty = word(base)?;
            ensure!(ty != modify, "{name} is a model modifier");
            if ty == instance || ty == adorn {
                let offset = word(base + 8)?;
                ensure!(
                    word(base + 12)? == u32::MAX
                        && word(base + 16)? == 0
                        && word(base + 20)? == 0x40,
                    "different inheritance in {name}"
                );
                if ty == instance {
                    ensure!(!primary && offset == 0, "different Instance in {name}");
                    primary = true;
                } else {
                    ensure!(
                        offsets[n] == 0 && offset > 0,
                        "different IAdornable in {name}"
                    );
                    offsets[n] = offset;
                }
            }
        }
        ensure!(primary && offsets[n] != 0, "missing base of {name}");
    }
    Ok((sites, offsets))
}

/// The dots of a cut text need a row, so a text without rows (at +0xd8, their number at +0xe0) first
/// gets an empty one and its height. Then the last row is cut, and used without counting again.
fn cut_rows(image: &Image) -> Result<[u32; 3]> {
    let code = image.whole(image.user("[FLog::Text]   ellipsis does fit")?)?;
    let calls: Vec<_> = (0..code.len())
        .filter(|&n| code[n].is_call_near())
        .collect();
    let mut found = Vec::new();
    for &[previous, add, high, cut] in calls.array_windows() {
        let before = &code[previous + 1..add];
        // The row vector can be passed directly or held in a register from
        // the first test of its length through the read after the cut.
        let Some(rows) = before
            .iter()
            .find(|i| i.code() == Code::Lea_r64_m && i.memory_displacement32() == 0xd8)
        else {
            continue;
        };
        let text = rows.memory_base();
        let data = rows.op0_register();
        let arg = &code[add - 1];
        let field = |i: &Instruction, base, offset| {
            i.memory_base() == base && i.memory_displacement32() == offset
        };
        let count = |i: &Instruction| {
            i.memory_size().size() == 4
                && (field(i, text, 0xe0) || (data != Register::RCX && field(i, data, 8)))
        };
        let tested = |offset| {
            before.iter().any(|i| {
                i.mnemonic() == Mnemonic::Cmp
                    && i.memory_size().size() == 1
                    && field(i, text, offset)
            })
        };
        if arg.op0_register() == Register::RCX
            && (arg.ip() == rows.ip()
                || (arg.mnemonic() == Mnemonic::Mov && arg.op1_register() == data))
            && before
                .iter()
                .any(|i| i.mnemonic() == Mnemonic::Cmp && count(i))
            && tested(0x32f)
            && tested(0x330)
            && code[high + 1].code() == Code::Mulss_xmm_xmmm32
            && code[high..cut]
                .iter()
                .any(|i| i.code() == Code::Cmp_rm8_imm8 && field(i, text, 0x328))
            && code
                .get(cut + 1)
                .is_some_and(|i| i.code() == Code::Mov_r32_rm32 && count(i))
        {
            let target = |i: usize| code[i].near_branch_target() as u32;
            found.push([target(add), target(high), code[cut].ip32()]);
        }
    }
    let [rows] = found[..] else {
        bail!("a text's last row is cut in {} places", found.len());
    };
    Ok(rows)
}

/// Undo, Redo and a cancelled recording can all play a step backwards. Redo
/// alone also plays one forwards. All three send the same signal as Reset.
fn history_steps(image: &Image) -> Result<[u32; 9]> {
    let reset = action_method(image, "ResetWaypoints")?;
    let signal = image.tail_jump(reset)?;
    let undo = image.user("Attempt to unplay before the change history")?;
    let redo = image.user("Attempt to play beyond change history")?;
    let back = image.nth_call(undo, 12)?;
    let forward = image.nth_call(redo, 12)?;
    let mut callers = image.callers(back)?;
    callers.retain(|&at| at != undo && at != redo);
    let [cancel] = callers[..] else {
        bail!("different calls to play a step backwards")
    };
    for at in [undo, redo] {
        ensure!(
            image.whole(at)?.iter().take(20).any(|i| {
                i.mnemonic() == Mnemonic::Lea
                    && i.memory_base() == Register::RCX
                    && i.memory_displacement32() == 0x168
            }),
            "different flag for a history being played"
        );
    }
    let played = |at, target| {
        let code = image.whole(at)?;
        let call = image.only_call(at, target)?;
        ensure!(
            code.windows(2).any(|w| {
                w[0].code() == Code::Mov_r64_rm64
                    && w[0].op0_register() == Register::RCX
                    && w[0].memory_displacement32() == 0x10
                    && w[1].ip32() == call
            }),
            "different history step"
        );
        Ok(call)
    };
    let moved = |at| {
        let call = image.only_call(at, signal)?;
        ensure!(
            image.whole(at)?.iter().any(|i| {
                i.mnemonic() == Mnemonic::Lea
                    && i.op0_register() == Register::RCX
                    && i.memory_displacement32() == 0x1f0
                    && i.next_ip32() == call
            }),
            "different history signal"
        );
        Ok(call)
    };
    Ok([
        reset,
        prologue(image, reset)?.into(),
        played(undo, back)?,
        image.only_call(redo, back)?,
        played(redo, forward)?,
        played(cancel, back)?,
        moved(undo)?,
        moved(redo)?,
        moved(cancel)?,
    ])
}

/// Both paths into Edit get the history service and call SetEnabled(true).
/// Keep the method itself and its callees intact for rbx (docs/building.md).
fn open_history(image: &Image) -> Result<[u32; 10]> {
    let signal = |method, offset| -> Result<Instruction> {
        let code = image.whole(method)?;
        code.iter()
            .skip_while(|i| {
                i.mnemonic() != Mnemonic::Lea
                    || i.op0_register() != Register::RCX
                    || i.memory_displacement32() != offset
            })
            .take(4)
            .find(|i| i.is_call_near())
            .copied()
            .context("no signal")
    };
    let begin = signal(action_method(image, "TryBeginRecording")?, 0x1e0)?.ip32();
    // FinishRecording either sends it itself or calls the routines for
    // Commit and Cancel, each of which sends the same signal.
    let finish = action_method(image, "FinishRecording")?;
    let end = match signal(finish, 0x1e8) {
        Ok(i) => i.near_branch_target() as u32,
        Err(_) => {
            let mut ends: Vec<_> = image
                .calls(finish)?
                .into_iter()
                .filter_map(|f| signal(f, 0x1e8).ok().map(|i| i.near_branch_target() as u32))
                .collect();
            ensure!(ends.len() >= 2, "no FinishRecording signal");
            ends.dedup();
            let [end] = ends[..] else {
                bail!("different FinishRecording signals")
            };
            end
        }
    };
    let clear = image.user("[FLog::ChangeHistoryPerformance] Clearing {} waypoints...")?;
    ensure!(
        image
            .whole(clear)?
            .iter()
            .any(|i| { i.code() == Code::Mov_rm64_r64 && i.memory_displacement32() == 0x148 }),
        "different number of waypoints"
    );
    let note = parts_noted(image)?;
    for user in image.users("SetEnabled")? {
        let Ok(set) = image.lea_into(user, Register::RAX) else {
            continue;
        };
        if !image.whole(set)?.iter().any(|i| {
            i.code() == Code::Mov_rm8_r8
                && i.memory_base() == Register::RCX
                && i.memory_displacement32() == 0x169
                && i.op1_register() == Register::DL
        }) {
            continue;
        }
        // An opening path gets the service, calls SetEnabled(true), then marks
        // the document ready. Two paths can share this sequence.
        let mut sites = Vec::new();
        for caller in image.callers(set)? {
            for w in image.whole(caller)?.windows(5) {
                let on = |i: Instruction| {
                    i.op0_register() == Register::DL && i.try_immediate(1).ok() == Some(1)
                };
                let service = |i: Instruction| {
                    i.mnemonic() == Mnemonic::Mov
                        && i.op0_register() == Register::RCX
                        && i.op1_register() == Register::RAX
                };
                if w[0].is_call_near()
                    && w[3].is_call_near()
                    && w[3].near_branch_target() == u64::from(set)
                    && (on(w[1]) && service(w[2]) || service(w[1]) && on(w[2]))
                    && w[4].code() == Code::Mov_rm8_imm8
                    && w[4].memory_displacement32() == 1
                    && w[4].immediate8() == 1
                {
                    sites.push((w[3].ip32(), w[0].near_branch_target()));
                }
            }
        }
        let (a, b) = match sites[..] {
            [(a, _)] => (a, a),
            [(a, get), (b, also)] if get == also => (a, b),
            _ => continue,
        };
        ensure!(
            image
                .whole(image.nth_call(set, 0)?)?
                .iter()
                .any(|i| { i.code() == Code::Mov_rm64_r64 && i.memory_displacement32() == 0xf0 }),
            "different current waypoint"
        );
        let tell = image.nth_call(set, 2)?;
        let told = image.only_call(set, tell)?;
        ensure!(
            image.whole(set)?.windows(3).any(|w| {
                let of = |i: &Instruction, to, at| {
                    i.mnemonic() == Mnemonic::Lea
                        && i.op0_register() == to
                        && i.memory_displacement32() == at
                };
                of(&w[0], Register::RCX, 0x210)
                    && of(&w[1], Register::RDX, 0x169)
                    && w[2].ip32() == told
            }),
            "different word of an enabled history"
        );
        let n = |at| prologue(image, at).map(u32::from);
        return Ok([
            a,
            b,
            told,
            n(tell)?,
            clear,
            begin,
            end,
            n(end)?,
            note,
            n(note)?,
        ]);
    }
    bail!("different calls to enable the history when opening a place")
}

/// SetWaypoint first calls this for the Workspace while the edited place runs, and it calls itself for
/// all that is in there. It compares each part with the waypoints, from the current one back.
fn parts_noted(image: &Image) -> Result<u32> {
    // Its unwind range is in pieces. Studio's own SetWaypoint, behind the method for scripts, ends with a jump.
    let next = |at: u32| -> HashSet<u32> {
        let code = image.pieces(at).unwrap_or_default();
        let end = code.last().map_or(at, Instruction::next_ip32);
        (code.iter())
            .filter(|i| i.is_call_near() || i.is_jmp_short_or_near())
            .map(|i| i.near_branch_target() as u32)
            .filter(|to| !(at..end).contains(to))
            .collect()
    };
    let mut near = HashSet::from([action_method(image, "SetWaypoint")?]);
    for _ in 0..3 {
        near = near.into_iter().flat_map(next).collect();
    }
    let mut found = Vec::new();
    for at in near {
        let code = image.pieces(at).unwrap_or_default();
        let reads = |field| {
            (code.iter())
                .any(|i| i.code() == Code::Mov_r64_rm64 && i.memory_displacement32() == field)
        };
        if reads(0x140) && reads(0x158) && image.calls_of(at, at)?.len() == 1 {
            found.push(at);
        }
    }
    let [note] = found[..] else {
        bail!("{} functions compare parts with the history", found.len());
    };
    Ok(note)
}

/// AtomicPoolArena's resize first calls its allocator. The branch at capacity
/// skips the atomic increment of the number of blocks checked out of the pool.
fn atomic_pool(image: &Image) -> Result<u32> {
    let table = image.class(".?AVAtomicPoolArena@RSL@@")?;
    let resize = (*image.pe.derva::<u64>(table + 6 * 8)? - image.base) as u32;
    let take = image.whole(image.nth_call(resize, 0)?)?;
    let full = take.windows(5).find(|w| {
        w[0].code() == Code::Mov_r64_rm64
            && w[0].memory_displacement64() == 0x20
            && w[1].mnemonic() == Mnemonic::Cmp
            && w[2].code() == Code::Jae_rel8_64
            && w[4].mnemonic() == Mnemonic::Cmpxchg
            && w[4].has_lock_prefix()
            && w[4].memory_base() == w[0].memory_base()
            && w[4].memory_displacement64() == 0x18
    });
    Ok(full.context("AtomicPoolArena capacity check")?[2].ip32())
}

/// See `Pools`. A new one is cleared, then its head is written: none used yet, and none that came back.
fn pools(image: &Image) -> Result<Pools> {
    let head = AhoCorasick::new([
        b"\xc7\x44\x24\x30\xff\xff\xff\xff\xc7\x44\x24\x34\0\0\0\0\x48\x8b\x4c\x24\x30\x48\x89",
    ])?;
    let solver = image.users_of(image.class(".?AVbtGjkEpaPenetrationDepthSolver@@")?)?;
    let table = image.pe.exception()?.image();
    let mut pools = Pools::default();
    for (lo, code) in crate::pe::code(image.pe) {
        for hit in head.find_iter(code) {
            let at = lo + hit.start() as u32;
            let maker = table[table.partition_point(|f| f.EndAddress <= at)].BeginAddress;
            let code = image.whole(maker)?;
            let cleared = code.iter().position(|i| {
                i.code() == Code::Mov_r32_imm32
                    && i.op0_register() == Register::R8D
                    && (0x40000..0x400000).contains(&i.immediate32())
            });
            let Some(cleared) = cleared else { continue };
            let size = code[cleared].immediate32();
            if solver.contains(&maker) {
                let jump = code[..cleared]
                    .iter()
                    .rfind(|i| i.code() == Code::Je_rel8_64);
                pools.collision = jump.context("a DataModel always has the pool")?.ip32();
                continue;
            }
            let place = |found: fn(&Instruction) -> bool| {
                (code
                    .iter()
                    .find(|i| i.is_ip_rel_memory_operand() && found(i)))
                .map(|i| i.ip_rel_memory_address() as u32)
            };
            let guard = place(|i| i.mnemonic() == Mnemonic::Cmp && i.immediate8() == 0xff);
            let pool = place(|i| i.code() == Code::Mov_rm64_r64);
            if let (Some(pool), Some(guard)) = (pool, guard) {
                pools.shared.push([pool, guard, size]);
            }
        }
    }
    ensure!(
        !pools.shared.is_empty() && pools.collision != 0,
        "not all of them are there: {pools:x?}"
    );
    Ok(pools)
}

/// See `Unknown`.
fn unknown(image: &Image) -> Result<Unknown> {
    let calls = |code: &[Instruction]| -> Vec<u32> {
        let calls = code.iter().filter(|i| i.is_call_near());
        calls.map(|i| i.near_branch_target() as u32).collect()
    };
    let set = image.user("[FLog::FastLogValueChanged] ...(previously unknown)...")?;
    let (outer, lock, unlock) = (image.callers(set)?.into_iter())
        .find_map(|f| match calls(&image.whole(f).ok()?)[..] {
            [lock, called, unlock] if called == set => Some((f, lock, unlock)),
            _ => None,
        })
        .context("nobody sets one with a lock")?;
    let part = (image.whole(outer)?.iter())
        .find(|i| i.mnemonic() == Mnemonic::Lea && i.memory_base() == Register::RCX)
        .context("no lock")?
        .memory_displacement32();
    // What adds one hashes its name with FNV-1a, then searches.
    let (entry, search) = (image.whole(set)?.iter())
        .filter(|i| i.is_call_near())
        .find_map(|call| {
            let code = image.whole(call.near_branch_target() as u32).ok()?;
            let hash = |i: &Instruction| i.immediate64() == 0xcbf29ce484222325;
            let from = (code.iter()).position(|i| i.code() == Code::Mov_r64_imm64 && hash(i))?;
            Some((call.ip() as u32, *calls(&code[from..]).first()?))
        })
        .context("nobody adds one")?;
    // The reader without the lock calls nothing else. Its unwind range is in pieces.
    let mut read = image.callers(search)?;
    read.dedup();
    read.retain(|&f| {
        image.pieces(f).is_ok_and(|code| {
            code.last().is_some_and(|i| i.mnemonic() == Mnemonic::Ret)
                && calls(&code) == [search, search]
        })
    });
    let [read] = read[..] else {
        bail!("{} functions search twice", read.len());
    };
    Ok(Unknown {
        set: image.calls_of(outer, set)?[0],
        entry,
        search: [search, prologue(image, search)?.into()],
        read: [read, prologue(image, read)?.into()],
        lock: [lock, unlock, part],
    })
}

/// See `Pools`. A digest of `n` centroids has at most `2 * n + 10` at rest, and room for five times as
/// many. With room for twice as many it only sorts them in more often.
fn digests(image: &Image) -> Result<Vec<[u32; 2]>> {
    let maker = image.user("[FLog::TDigest] Specified buffer size is too small.")?;
    let is = |at: u32, n: f64| image.pe.derva::<u64>(at).is_ok_and(|v| *v == n.to_bits());
    let times = (image.whole(maker)?.into_iter())
        .find(|i| {
            i.code() == Code::Mulsd_xmm_xmmm64
                && i.is_ip_rel_memory_operand()
                && is(i.ip_rel_memory_address() as u32, 5.)
        })
        .context("no room for five times as many")?;
    let two = (image.data_sections.iter().filter(|s| !s.2))
        .find_map(|(at, data, _)| {
            let n = (data.as_chunks::<8>().0.iter()).position(|v| *v == 2f64.to_le_bytes())?;
            Some(at + 8 * n as u32)
        })
        .context("no 2.0")?;
    let next = times.next_ip() as u32;
    Ok(vec![[next - 4, two.wrapping_sub(next)]])
}

/// The three broadphase pools take the first whole number of records over 1024 bytes.
/// 22 records of 48 bytes, for instance, take 1056 bytes in a 1152-byte block.
/// At 1152, groups of 8, 12 and 48 bytes fill that same block exactly.
fn cell_blocks(image: &Image) -> Result<Vec<[u32; 2]>> {
    // xor edx,edx; mov eax,1024; div rcx; inc rax; imul rax,r8
    let size =
        AhoCorasick::new([b"\x33\xd2\xb8\0\x04\0\0\x48\xf7\xf1\x48\xff\xc0\x49\x0f\xaf\xc0"])?;
    let mut room = Vec::new();
    for (lo, code) in crate::pe::code(image.pe) {
        for hit in size.find_iter(code) {
            room.push([lo + hit.start() as u32 + 3, 1151]);
        }
    }
    ensure!(room.len() == 3, "found {} physics cell pools", room.len());
    Ok(room)
}

/// See `Pools`. A full table of this kind doubles up to 16,384 entries, and then gets as many more each
/// time. The engine has one for each kind of key and value, and one code for all from pointers to
/// numbers: the most used of them, which also has the pairs.
fn pairs(image: &Image) -> Result<u32> {
    // mov r9d,[rcx+4]; mov eax,4000h; mov rsi,r8; mov rdi,rdx; mov rbx,rcx; cmp r9d,eax; ja
    let grow =
        b"\x44\x8b\x49\x04\xb8\0\x40\0\0\x49\x8b\xf0\x48\x8b\xfa\x48\x8b\xd9\x44\x3b\xc8\x77";
    // Alternatively, cmp r10d,4000h; select the growth with cmovbe before reserve.
    let compare =
        b"\x41\x81\xfa\0\x40\0\0\x48\x8d\x44\x24\x38\x49\x0f\x46\xc1\x8b\x10\x41\x03\xd2\xe8";
    // mov r9d,1; mov r8,rsi; mov rdx,rdi; mov rcx,rbx; call insert
    let insert = b"\x41\xb9\x01\0\0\0\x4c\x8b\xc6\x48\x8b\xd7\x48\x8b\xcb\xe8";
    // shr rax,3; mov r15,rdx; imul esi,eax,9E3779B1h, and add rdx,rdx; cmp rbp,[rcx+rdx*8]
    let hash = b"\x48\xc1\xe8\x03\x4c\x8b\xfa\x69\xf0\xb1\x79\x37\x9e";
    let entry = b"\x48\x03\xd2\x48\x3b\x2c\xd1";
    let has = |code: &[u8], part: &[u8]| code.windows(part.len()).position(|w| w == part);
    let finder = AhoCorasick::new([grow, compare])?;
    let (mut limits, mut inserts) = (Vec::new(), Vec::new());
    for (lo, code) in crate::pe::code(image.pe) {
        for hit in finder.find_iter(code) {
            let (literal, insert, hash) = match hit.pattern().as_usize() {
                0 => (5, insert, hash),
                _ => (
                    3,
                    b"\x41\xb9\x01\0\0\0\x4c\x8b\xc3\x48\x8b\xd6\x48\x8b\xcf\xe8",
                    b"\x48\xc1\xe8\x03\x4c\x8b\xe2\x69\xf0\xb1\x79\x37\x9e",
                ),
            };
            let Some(call) = has(&code[hit.end()..hit.end() + 0x40], insert) else {
                continue;
            };
            let to = crate::pe::rel(code, hit.end() + call + insert.len() - 1, lo, 5);
            let body = image.pe.derva_slice::<u8>(to, 0x100).unwrap_or_default();
            if has(body, hash).is_some() && has(body, entry).is_some() {
                limits.push(lo + hit.start() as u32 + literal);
                inserts.push(to);
            }
        }
    }
    let users = image.scan(&inserts, Mnemonic::Call)?;
    let most = (0..users.len()).max_by_key(|&i| users[i].len());
    Ok(limits[most.context("no such table")?])
}

/// See `Pools`. The ring for what mice do has room for 16,384 messages of Windows. What makes, fills and
/// reads it are neighbours, with that number in five places. Headless has no mouse.
fn raw_input(image: &Image) -> Result<Vec<[u32; 2]>> {
    let from = image.user("WindowsRawInputEventBuffer read requires output storage")? - 0x100;
    let code = image.pe.derva_slice::<u8>(from, 0x200)?;
    let room = (from..).zip(code.windows(4)).filter_map(|(at, four)| {
        let new = match i32::from_le_bytes(four.try_into().unwrap()) {
            0x4000 => 0x100,
            0x3fff => 0xff,
            -0x4000 => -0x100,
            _ => return None,
        };
        Some([at, new as u32])
    });
    let room: Vec<_> = room.collect();
    ensure!(room.len() == 5, "the number is in {} places", room.len());
    Ok(room)
}

/// A server keeps two bitstreams for every object it could send, even those out of streaming
/// range. Each getter also knows how to make one for an object outside the replication table.
fn bitstreams(image: &Image) -> Result<[u32; 3]> {
    let class = image.class(".?AV?$_Ref_count_obj2@UCachedBitstream@Network@RBX@@@std@@")?;
    let users = image.users_of(class)?;
    let add = image.user("[FLog::ReplicationDataLifetime] Creating MRD for %s(%s)")?;
    let code = image.whole(add)?;
    let pair: Vec<_> = (code.iter())
        .filter(|i| i.is_call_near() && users.contains(&(i.near_branch_target() as u32)))
        .collect();
    let [first, second] = pair[..] else {
        bail!("no pair of cached bitstreams")
    };
    let flag = |i: &Instruction| i.code() == Code::Cmp_rm8_imm8 && i.immediate8() == 0;
    let gate = code
        .windows(2)
        .rfind(|w| {
            flag(&w[0])
                && !matches!(w[0].memory_base(), Register::RBP | Register::RSP)
                && w[1].code() == Code::Je_rel32_64
                && w[1].ip() < first.ip()
                && w[1].near_branch_target() > second.ip()
        })
        .context("no switch for the pair")?;
    let mut getters = Vec::new();
    for f in users {
        for w in image.whole(f)?.windows(3) {
            // Same server flag, compared with an immediate zero or a freshly cleared sil.
            let cleared = w[0].code() == Code::Xor_r32_rm32
                && w[0].op0_register() == Register::ESI
                && w[0].op1_register() == Register::ESI
                && w[1].code() == Code::Cmp_rm8_r8
                && w[1].op1_register() == Register::SIL;
            if (flag(&w[1]) || cleared)
                && w[1].memory_base() == Register::RCX
                && w[1].memory_displacement64() == gate[0].memory_displacement64()
                && w[2].code() == Code::Jne_rel8_64
            {
                let at = w[2].near_branch_target() as u32;
                // test r8,r8 or r9,r9 / je to allocate a fresh 152-byte stream.
                let test = image.pe.derva::<[u8; 5]>(at)?;
                let fresh = (at + 5).wrapping_add_signed(test[4] as i8 as i32);
                if matches!(*test, [0x4d, 0x85, 0xc0 | 0xc9, 0x74, _])
                    && *image.pe.derva::<[u8; 5]>(fresh)? == [0xb9, 0x98, 0, 0, 0]
                {
                    getters.push(at + 3);
                }
            }
        }
    }
    let [a, b] = getters[..] else {
        bail!("expected two bitstream getters")
    };
    Ok([a, b, gate[1].ip32()])
}

/// See `Pools`. A server's socket may take 100,000 packets at once and has a list of that length for
/// them. All others take 32, and what is left comes next.
fn packets(image: &Image) -> Result<Vec<[u32; 2]>> {
    let owner = image.user(
        "[DFLog::RbxTransportQuicServerSocket] Could not enable SO_TIMESTAMPNS on RtcIo server socket ({}). Kernel timestamps disabled.",
    )?;
    let option = (image.whole(owner)?.into_iter())
        .find(|i| i.code() == Code::Mov_r64_imm64 && i.immediate64() >> 32 == 100_000)
        .context("another number of packets")?;
    Ok(vec![[option.next_ip() as u32 - 4, 4096]])
}

/// Studio's public settings alone exceed its 1.5 MiB cache. Give its larger mapping a
/// separate name so a running Studio with the old layout keeps using its own.
fn startup_cache(image: &Image) -> Result<Vec<[u32; 2]>> {
    let owner = image
        .user("[FLog::BackendConfigCacheManager] Failed to create shared memory {}. ({}: {})")?;
    let size = image
        .whole(owner)?
        .into_iter()
        .find(|i| i.code() == Code::Mov_rm64_imm32 && i.immediate32() == 0x180000)
        .context("another startup cache size")?;
    let names = image.user(
        "[FLog::BackendConfigCacheManager] Version is invalid, use default shared memory instead",
    )?;
    let code = image.whole(names)?;
    let name = |s: &str| {
        code.iter()
            .filter(|i| i.is_ip_rel_memory_operand())
            .map(|i| i.ip_rel_memory_address() as u32)
            .find(|&at| image.name(at) == Some(s))
            .with_context(|| format!("no cache named {s}"))
    };
    let suffix = name("BackendConfigCacheManager")? + "BackendConfigCache".len() as u32;
    Ok(vec![
        [suffix, u32::from_le_bytes(*b"Reni")],
        [suffix + 4, u32::from_le_bytes(*b"um4\0")],
        [name("BCCM-Default")?, u32::from_le_bytes(*b"RCM4")],
        [size.next_ip() as u32 - 4, 4 << 20],
    ])
}

/// See `Pools`.
fn settings_text(image: &Image) -> Result<[u32; 3]> {
    let class = image.class(".?AVBackendConfigManager@Studio@RBX@@")?;
    for maker in image.users_of(class)? {
        let [main] = image.callers(maker)?[..] else {
            continue;
        };
        let code = image.whole(maker)?;
        for w in code.windows(2) {
            if w[0].mnemonic() != Mnemonic::Lea || w[1].mnemonic() != Mnemonic::Call {
                continue;
            }
            // Until it has a text, it shares an empty one.
            let part = image.decode(w[1].near_branch_target() as u32)?;
            let text = part.windows(2).find(|w| {
                w[0].is_ip_rel_memory_operand()
                    && w[1].code() == Code::Mov_rm64_r64
                    && w[1].op1_register() == w[0].op0_register()
            });
            if let Some(text) = text {
                let at = w[0].memory_displacement32() + text[1].memory_displacement32();
                let call = (image.whole(main)?.into_iter())
                    .find(|i| i.is_call_near() && i.near_branch_target() as u32 == maker)
                    .context("another call")?;
                let class = image.class(".?AUStringSharedBufferImpl@RBX@@")?;
                return Ok([call.ip() as u32, at, class]);
            }
        }
    }
    bail!("nobody makes its owner")
}

/// See `Pools`. The one that makes it is the first function of its owner's class, the one that ends
/// it the third.
fn sound_pool(image: &Image) -> Result<[u32; 3]> {
    let maker = image.user("AudioBufferPool")?;
    let callers = image.callers(maker)?;
    let [start] = callers[..] else {
        bail!("{} functions make the pool", callers.len());
    };
    let slots = image.ro_pointer_slots_many(&[start]).remove(0);
    let slot = slots.first().context("nobody has it as a method")?;
    let stop = (*image.pe.derva::<u64>(slot + 16)? - image.base) as u32;
    let call = |function, right: &dyn Fn(u32) -> bool| {
        (image.whole(function)?.iter())
            .find(|i| i.code() == Code::Call_rel32_64 && right(i.near_branch_target() as u32))
            .map(|i| i.ip32())
            .with_context(|| format!("no such call in {function:#x}"))
    };
    // `if (this->pool) delete this->pool`
    let ends = b"\x48\x8b\x49\x10\x48\x85\xc9\x0f\x85";
    let size = (image.whole(maker)?.iter())
        .find(|i| i.code() == Code::Mov_r32_imm32 && i.op0_register() == Register::ECX)
        .context("no size")?
        .immediate32();
    Ok([
        call(start, &|to| to == maker)?,
        call(stop, &|to| {
            image
                .pe
                .derva_slice::<u8>(to, 9)
                .is_ok_and(|code| code == ends)
        })?,
        size,
    ])
}

/// SharedString's pool moves a new string twice, from the lookup key to a temporary and
/// from there into the entry. Require that the temporary and the final entry both go
/// through the same destructor table. Otherwise a file pointer might reach operator delete.
fn patch_text(image: &Image) -> Result<[u32; 2]> {
    let pattern = AhoCorasick::new([
        &b"\x49\x63\x47\x10\x89\x45\xaf\x49\x8b\x84\xc4"[..], // index at key+16
        &b"\x48\x63\x47\x10\x48\x8d\x15"[..],                 // index at entry+16, lea table
        &b"\x49\x63\x0f\x89\x4d\xf7\x48\x8b\xc1\x48\x8d\x0d"[..], // r15 already points at the index
    ])?;
    let mut found = Vec::new();
    let mut destructors = Vec::new();
    for (lo, code) in crate::pe::code(image.pe) {
        for hit in pattern.find_iter(code) {
            if hit.pattern().as_usize() == 1 {
                if code[hit.end()..].get(4..18)
                    == Some(b"\x48\x8b\x14\xc2\x48\x8d\x4f\x18\xff\xd2\x90\x48\x8b\xcf")
                {
                    destructors.push(crate::pe::rel(code, hit.start(), lo, 11));
                }
                continue;
            }
            // Both moves use the same table. The temporary, at rbp-49h or rbp-1,
            // is then destroyed through the table used for the final entry.
            let b = &code[hit.start()..];
            let offsets = if hit.pattern().as_usize() == 0
                && b.len() >= 102
                && &b[15..25] == b"\x49\x8d\x57\x18\x48\x8d\x4d\xb7\xff\xd0"
                && b[7..15] == b[48..56]
                && &b[56..66] == b"\x48\x8d\x4f\x18\x48\x8d\x55\xb7\xff\xd0"
                && &b[84..92] == b"\x48\x63\x45\xaf\x49\x8b\x84\xc4"
                && &b[96..102] == b"\x48\x8d\x4d\xb7\xff\xd0"
            {
                [11, 92]
            } else if hit.pattern().as_usize() == 2
                && b.len() >= 120
                && crate::pe::rel(b, 9, lo + hit.start() as u32, 7) == 0
                && &b[16..20] == b"\x48\x8b\x84\xc1"
                && &b[24..34] == b"\x49\x8d\x57\x08\x48\x8d\x4d\xff\xff\xd0"
                && &b[58..61] == b"\x4c\x8d\x3d"
                && crate::pe::rel(b, 58, lo + hit.start() as u32, 7) == 0
                && &b[65..69] == b"\x49\x8b\x84\xc7"
                && b[20..24] == b[69..73]
                && &b[73..83] == b"\x48\x8d\x4b\x18\x48\x8d\x55\xff\xff\xd0"
                && &b[102..110] == b"\x48\x63\x45\xf7\x49\x8b\x84\xc7"
                && &b[114..120] == b"\x48\x8d\x4d\xff\xff\xd0"
            {
                [20, 110]
            } else {
                continue;
            };
            let slots = offsets.map(|i| u32::from_le_bytes(b[i..i + 4].try_into().unwrap()));
            let [take, drop] = slots.map(|slot| {
                let f = image.pe.derva::<u64>(slot).ok()?.checked_sub(image.base)?;
                image.pe.derva_slice::<u8>(f.try_into().ok()?, 45).ok()
            });
            let reset = b"\x48\x89\x42\x10\x48\xc7\x42\x18\x0f\0\0\0\x88\x02\xc3";
            ensure!(
                take.is_some_and(|t| t[..42].ends_with(reset) || t.ends_with(reset))
                    && drop.is_some_and(|d| d.starts_with(
                        b"\x40\x53\x48\x83\xec\x20\x48\x8b\x51\x18\x48\x8b\xd9\x48\x83\xfa"
                    ) && matches!(d[16..18], [16, 0x72] | [15, 0x76])),
                "unrecognized string storage at {lo:#x}"
            );
            found.push(slots);
        }
    }
    let [slots] = found[..] else {
        bail!("shared string tables: {found:x?}")
    };
    ensure!(
        destructors.contains(&slots[1]),
        "unrecognized SharedString destructor"
    );
    Ok(slots)
}

/// See `PatchTree`.
fn patch_tree(image: &Image) -> Result<PatchTree> {
    fn one(what: &str, mut found: Vec<u32>) -> Result<u32> {
        found.sort_unstable();
        found.dedup();
        let [one] = found[..] else {
            bail!("{what}: {found:x?}");
        };
        Ok(one)
    }
    // Studio tells scripts of a method in a function that loads its address and that of a
    // destructor. Lists of names have destructors only, which many use.
    let method = |name: &str| {
        let mut found = Vec::new();
        for f in image.users(name)? {
            let own: Vec<_> = (image.whole(f)?.iter())
                .filter(|i| i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand())
                .map(|i| i.ip_rel_memory_address() as u32)
                .filter(|&at| image.is_code(at))
                .collect();
            if let [f, end] = own[..]
                && f != end
                && image.users_of(f)?.len() < 20
            {
                found.push(f);
            }
        }
        one(name, found)
    };
    // Also behind an `int3` and past the first piece.
    let below = |f: u32| -> Vec<u32> {
        let code = [image.whole(f), image.pieces(f)]
            .into_iter()
            .flatten()
            .flatten();
        (code.filter(|i| i.mnemonic() == Mnemonic::Call))
            .map(|i| i.near_branch_target() as u32)
            .collect()
    };
    // The one below a function that calls itself.
    let recursive = |f: u32| {
        let own = below(f).into_iter().filter(|&g| below(g).contains(&g));
        one(&format!("what calls itself below {f:#x}"), own.collect())
    };
    let folder = image.class(".?AVFolder@RBX@@")?;
    let virtual_at =
        |slot: u32| -> Result<u32> { Ok((*image.pe.derva::<u64>(slot)? - image.base) as u32) };
    // Some methods only jump to a virtual function.
    let of_folder = |f: u32| {
        let jump = image.decode(f)?.last().copied().context("no code")?;
        ensure!(
            jump.code() == Code::Jmp_rm64,
            "{f:#x} is no virtual function"
        );
        virtual_at(folder + jump.memory_displacement32())
    };

    let by_path = recursive(method("findFirstChild")?)?;
    let inner = image.calls(by_path)?.into_iter().filter(|&f| f != by_path);
    let (may, by_name): (Vec<_>, Vec<_>) = inner.partition(|&f| {
        image
            .decode(f)
            .is_ok_and(|c| c[0].mnemonic() == Mnemonic::Cmp)
    });
    let (may, by_name) = (one("may look", may)?, one("a child by its name", by_name)?);
    let list = method("GetChildren")?;
    let set_parent = image.user(
        "[FLog::InstanceTreeManipulation] Instance %p: Setting parent to: %p. Old parent: %p",
    )?;
    let look = [
        by_name,
        list,
        recursive(method("GetDescendants")?)?,
        recursive(method("FindFirstChildWhichIsA")?)?,
        method("FindFirstChildOfClass")?,
        image.tail_jump(method("ClearAllChildren")?)?,
        method("remove")?,
        set_parent,
        one("a copy", image.calls(of_folder(method("clone")?)?)?)?,
        of_folder(method("destroy")?)?,
        method("QueryDescendants")?,
        method("FindFirstDescendant")?,
        method("GetDescendants")?,
    ];
    // It tells the new parent and, in a virtual function, everything above that.
    let slots = (0..70).map(|i| virtual_at(folder + 8 * i));
    let slots = slots.collect::<Result<Vec<_>>>()?;
    let mut tells = Vec::new();
    for f in image.calls(set_parent)? {
        if image.callers(f)? != [set_parent] {
            continue;
        }
        let mut called = image.calls(f)?;
        called.sort_unstable();
        called.dedup();
        for g in called {
            let own = image.calls_of(f, g)?;
            let above = slots.iter().map(|&s| image.calls_of(s, g));
            let mut above = above.collect::<Result<Vec<_>>>()?;
            above.retain(|calls| !calls.is_empty());
            if own.len() == 2 && above.len() == 1 && !image.calls(g)?.is_empty() {
                tells.push([own, above.remove(0)].concat());
            }
        }
    }
    let [tells] = &tells[..] else {
        bail!("what tells of a child: {tells:x?}");
    };

    let reader = image.user("Binary Serializer had no valid net asset manager")?;
    let verify =
        image.user("[FLog::DataModelPatchConfigurer] deserializeAndVerifyPatch with blake2b")?;
    let mut read = Vec::new();
    for f in image.calls(verify)? {
        if let [f] = image.calls(f)?[..]
            && image.calls(f)?.contains(&reader)
        {
            read.push(f);
        }
    }
    // It makes a counter, adds two facts and sends it.
    let code = image.whole(reader)?;
    let count = |name| {
        let slots = image.ro_pointer_slots_many(&[image.text(name)?]).concat();
        (code.iter())
            .skip_while(|i| {
                !i.is_ip_rel_memory_operand()
                    || !slots.contains(&(i.ip_rel_memory_address() as u32))
            })
            .filter(|i| i.mnemonic() == Mnemonic::Call)
            .nth(3)
            .with_context(|| format!("{reader:#x} doesn't count {name}"))
    };
    let counts = [
        count("RbxmContainsLuaBytecodePrehashCounter")?,
        count("LuaBytecodePrehashSerializedCounter")?,
    ];
    ensure!(
        counts[0].near_branch_target() == counts[1].near_branch_target(),
        "two ways to send a counter"
    );
    let mut own = Vec::new();
    for f in below(image.user("Patching data model with launch intent %u")?) {
        own.extend(recursive(f));
    }

    let displacements = |f: u32| -> Result<Vec<Instruction>> {
        let code = image.decode(f)?.into_iter();
        Ok(code.filter(|i| i.memory_base() != Register::None).collect())
    };
    let children = displacements(list)?;
    let at: Vec<_> = (children.iter())
        .filter(|i| i.memory_base() == Register::RCX)
        .map(|i| i.memory_displacement32())
        .collect();
    let children = shared_field(&at).context("the children are no shared_ptr")?;
    let hidden = displacements(may)?;
    let [byte, class, bits] = hidden[..] else {
        bail!("{may:#x} looks elsewhere")
    };
    let hidden_bits = (image.decode(may)?.iter())
        .find(|i| i.code() == Code::Mov_r64_imm64)
        .context("no bits that count")?
        .immediate64();
    let code = image.whole(verify)?;
    let context = (code.windows(2))
        .find(|w| {
            w[0].code() == Code::Mov_r64_rm64
                && w[0].op1_kind() == OpKind::Memory
                && w[1].code() == Code::And_rm64_imm8
                && w[1].op0_register() == w[0].op0_register()
        })
        .context("the patch has no context")?[0]
        .memory_displacement32();
    let hook = |f| Ok([f, prologue(image, f)?.into()]);
    Ok(PatchTree {
        look: look.map(hook).into_iter().collect::<Result<Vec<_>>>()?[..].try_into()?,
        tells: tells[..].try_into()?,
        read: one("what reads a model", read)?,
        counts: [
            counts[0].ip() as u32,
            counts[1].ip() as u32,
            start(image, counts[0].near_branch_target() as u32, 5)?.into(),
        ],
        own: one("what marks Roblox's scripts", own)?,
        may,
        children,
        context,
        hidden: [byte, class, bits].map(|i| i.memory_displacement32()),
        hidden_bits,
    })
}

/// See `Render::patch_check`.
fn patch_check(image: &Image) -> Result<[u32; 2]> {
    let check = image
        .user("[FLog::DataModelPatchConfigurer] performDeferredSignatureCheck: performing check")?;
    let page = image.user(
        "[FLog::LuaAppExperienceController] luaAppInteractiveSignal: performDeferredSignatureCheck",
    )?;
    let code = image.whole(page)?;
    let calls = code
        .iter()
        .filter(|i| i.op0_kind() == OpKind::NearBranch64 && i.is_call_near());
    let calls: Vec<_> = calls.map(|i| i.near_branch_target() as u32).collect();
    (calls.windows(2).find(|c| c[1] == check))
        .map(|c| [c[0], c[1]])
        .context("the start page checks nothing")
}

/// The first virtual function it calls gives the button's action.
fn plugin_button(image: &Image) -> Result<[u32; 2]> {
    let slot = image.class(".?AVPluginToolbarButtonRelay@@")? + 4 * 8;
    let code = image.whole((*image.pe.derva::<u64>(slot)? - image.base) as u32)?;
    let action = (code.iter())
        .find(|i| i.code() == Code::Call_rm64 && i.op0_kind() == OpKind::Memory)
        .context("no virtual call")?;
    Ok([slot, action.memory_displacement32()])
}

/// See `Render::test_start`.
fn test_start(image: &Image) -> Result<[u32; 2]> {
    let callers = image.callers(image.user("SetStudioIsRunMode")?)?;
    let [start] = callers[..] else {
        bail!("{callers:x?} make the DataModels of a test");
    };
    Ok([start, prologue(image, start)?.into()])
}

/// See `Render::place_write`.
fn place_write(image: &Image) -> Result<[u32; 3]> {
    let writers = image.users("</roblox>")?;
    let through = image.scan(&writers, Mnemonic::Call)?.concat();
    let mut found = Vec::new();
    for f in image.scan(&through, Mnemonic::Call)?.concat() {
        let code = image.whole(f)?;
        let mut stores: Vec<_> = (code.iter())
            .filter(|i| i.op0_kind() == OpKind::Memory)
            .filter(|i| {
                !matches!(
                    i.memory_base(),
                    Register::RBP | Register::RSP | Register::RIP
                )
            })
            .filter(|i| !matches!(i.mnemonic(), Mnemonic::Cmp | Mnemonic::Call))
            .map(|i| (i.memory_displacement32(), i.memory_size().size()))
            .filter(|s| s.0 != 0)
            .collect();
        stores.dedup();
        if let [ref ids @ .., (camera, 16), (_, 16), (_, 16), (set, 1)] = stores[..]
            && ids == [(0x20, 8), (0x28, 8), (0x30, 8), (0x38, 4)]
            && set == camera + 48
        {
            found.push([f, prologue(image, f)?.into(), camera]);
        }
    }
    let [writer] = found[..] else {
        bail!("{found:x?} write a test's place");
    };
    Ok(writer)
}

/// The embedded property writer calls the ordinary column writers too.
/// Each loops over the input vector once per byte, most significant first.
fn place_numbers(image: &Image) -> Result<[u32; 4]> {
    let write = image.user("Empty SharedString slot was not gathered for embedded property %s")?;
    let mut found = [0; 4];
    let mut append = None;
    let mut seen = HashSet::new();
    for call in image.whole(write)?.iter().filter(|i| i.is_call_near()) {
        let at = call.near_branch_target() as u32;
        if !seen.insert(at) {
            continue;
        }
        let calls = image.calls(at)?;
        let width = calls.len();
        if !matches!(width, 4 | 8) || calls.iter().any(|&v| v != calls[0]) {
            continue;
        }
        // Check the input's end pointer, element stride and each one-byte append.
        let body = image.whole(at)?;
        let mut loads = Vec::new();
        let mut shifts = Vec::new();
        let (mut lengths, mut bytes, mut signs, mut floats) = (0, 0, 0, 0);
        for i in &body {
            if i.memory_index_scale() as usize == width && i.op1_kind() == OpKind::Memory {
                loads.push(i.memory_displacement32());
                floats += usize::from(i.mnemonic() == Mnemonic::Movss);
            }
            match i.mnemonic() {
                Mnemonic::Sar if i.immediate8() == width.trailing_zeros() as u8 => lengths += 1,
                Mnemonic::Rol | Mnemonic::Shr | Mnemonic::Sar => shifts.push(i.immediate8()),
                Mnemonic::Mov
                    if i.op0_register() == Register::R8D
                        && i.code() == Code::Mov_r32_imm32
                        && i.immediate32() == 1 =>
                {
                    bytes += 1
                }
                Mnemonic::Xor if matches!(i.op0_register(), Register::AL | Register::CL) => {
                    signs += 1
                }
                _ => {}
            }
        }
        if bytes != width
            || lengths != 2 * width
            || !body.iter().any(|i| {
                i.code() == Code::Mov_r64_rm64
                    && i.memory_base() == Register::RDX
                    && i.memory_displacement32() == 8
            })
        {
            continue;
        }
        let kind = match (floats, signs, &loads[..], &shifts[..]) {
            // A rotate of the float bits, or the same shifts folded together.
            (4, 0, [0, 0, 0, 0], [1, 24, 1, 16, 1, 8, 1] | [23, 15, 7, 31]) => 0,
            (0, 0, [3, 2, 0, 0], [8]) => 1,
            (0, 4, [0, 0, 0, 0], [31, 24, 31, 16, 31, 8, 31]) => 2,
            (
                0,
                8,
                [0, 0, 0, 0, 0, 0, 0, 0],
                [63, 56, 63, 48, 63, 40, 63, 32, 63, 24, 63, 16, 63, 8, 63],
            ) => 3,
            _ => continue,
        };
        ensure!(
            found[kind] == 0
                && prologue(image, at)? == 15
                && *append.get_or_insert(calls[0]) == calls[0],
            "inconsistent binary column writers"
        );
        found[kind] = at;
    }
    ensure!(!found.contains(&0), "missing binary column writer");
    // The shared append tests capacity, copies to data + length, then adds to length.
    let body = image.whole(append.unwrap())?;
    let field = |code, base, offset| {
        body.iter().any(|i| {
            i.code() == code && i.memory_base() == base && i.memory_displacement32() == offset
        })
    };
    ensure!(
        field(Code::Mov_r64_rm64, Register::RCX, 8)
            && (field(Code::Cmp_r64_rm64, Register::RCX, 16)
                || field(Code::Cmp_r64_rm64, Register::RBX, 16))
            && field(Code::Add_r64_rm64, Register::RBX, 0)
            && field(Code::Add_rm64_r64, Register::RBX, 8),
        "different binary column buffer"
    );
    Ok(found)
}

/// See `Render::place_stream`.
fn place_stream(image: &Image, writer: u32) -> Result<[u32; 8]> {
    // The one place where a function calls one of these.
    let call = |from: u32, to: &[u32]| {
        let mut calls: Vec<_> = (image.whole(from)?.iter())
            .filter(|i| i.is_call_near() && to.contains(&(i.near_branch_target() as u32)))
            .map(|i| (i.near_branch_target() as u32, i.ip() as u32))
            .collect();
        calls.dedup_by_key(|c| c.0);
        let [call] = calls[..] else {
            bail!("{from:#x} calls {calls:x?} of {to:x?}");
        };
        Ok(call)
    };
    let writers = image.users("</roblox>")?;
    let (whole, text) = call(writer, &image.scan(&writers, Mnemonic::Call)?.concat())?;
    let (serializer, _) = call(whole, &writers)?;
    let chunk = "Chunk %s is too large to serialize (%zu bytes, max is %zu bytes)";
    let (chunk, _) = call(serializer, &image.users(chunk)?)?;
    let code = image.whole(image.user("DataModelLoader::loadPlaySoloServer")?)?;
    // The first entry of the table is what runs the work: a jump to `writer`.
    let leads = |table: u32| {
        let first = image.pe.derva::<u64>(table).ok()?.checked_sub(image.base)? as u32;
        (image.is_code(first) && image.tail_jump(first).ok()? == writer).then_some(table)
    };
    let (at, table) = (code.iter().enumerate())
        .filter(|(_, i)| i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand())
        .find_map(|(n, i)| Some((n, leads(i.ip_rel_memory_address() as u32)?)))
        .context("loadPlaySoloServer has no work for the place")?;
    let work = (code[at..].iter())
        .find(|i| i.is_call_near())
        .context("nothing does the work for loadPlaySoloServer")?
        .near_branch_target() as u32;
    let head = image.users("The file header is corrupted, unexpected signature: %s")?;
    let reader = image.user("FileHeader objects %u exceeds maximum for data size %zu")?;
    let (header, head) = call(reader, &head)?;
    Ok([
        text,
        chunk,
        prologue(image, chunk)?.into(),
        work,
        prologue(image, work)?.into(),
        table,
        head,
        start(image, header, 5)?.into(),
    ])
}

/// `push` adds one to the count of its kind, `pop` takes one away.
fn throttle(image: &Image) -> Result<u32> {
    let slot = image.class(".?AVRenderThrottleModel@Studio@RBX@@")? + 2 * 8;
    for (slot, by) in [(slot, 1), (slot + 8, u32::MAX)] {
        let count = (*image.pe.derva::<u64>(slot)? - image.base) as u32;
        ensure!(
            (image.whole(count)?.iter())
                .any(|i| i.code() == Code::Mov_r32_imm32 && i.immediate32() == by),
            "{count:#x} does not count by {by:#x}"
        );
    }
    Ok(slot)
}

/// See `Render::closing`.
fn closing(image: &Image) -> Result<[u32; 5]> {
    let method = |slot| anyhow::Ok((*image.pe.derva::<u64>(slot)? - image.base) as u32);
    let manager = image.class(".?AVDataModelManager@RBX@@")? + 2 * 8;
    let destroy = image.user("[FLog::CloseDataModel] doCloseDataModel - %p")?;
    ensure!(
        method(manager)? == image.user("[FLog::CloseDataModel] Wait returned %u")?
            && method(manager + 8)?
                == image.user("[FLog::CloseDataModel] Finished waiting on lock")?
            && image.calls(method(manager + 16)?)?.contains(&destroy),
        "DataModelManager does not drain, lock and destroy from {manager:#x} on"
    );
    let context = image.class(".?AVEngineContext@RBX@@")? + 8;
    let slots: Vec<u64> = (image.whole(method(context)?)?.iter())
        .filter(|i| i.code() == Code::Call_rm64 && i.memory_base() == Register::RAX)
        .map(|i| i.memory_displacement64())
        .collect();
    ensure!(
        slots.starts_with(&[0x10, 0x18, 0x20]),
        "EngineContext does not drain, lock and destroy at {context:#x}: {slots:x?}"
    );
    let drain = "[FLog::CloseDataModel] Drain: asked {} participants, {} reported outstanding work; {} BindToClose, {} OnClose";
    let state = model_kind(image, image.user(drain)?)?;
    let start = image.user("[FLog::TaskSchedulerRun] JobStart %s")?;
    for turn in image.users("Attempting to lock a DataModel within a blockingCall")? {
        if image.calls(turn)?.contains(&start) {
            let prologue = prologue(image, turn)?.into();
            return Ok([context, manager, state, turn, prologue]);
        }
    }
    bail!("nothing locks a DataModel and starts a job");
}

/// See `Render::replicator`.
fn replicator(image: &Image) -> Result<[u32; 4]> {
    let provide = image.class(".?AVServerReplicator@Network@RBX@@")? + 44 * 8;
    let step = image.class(".?AVNetworkDisconnectCleanupJob@Network@RBX@@")? + 8 * 8;
    let disconnect = image.user("[FLog::Network] Lost connection with reason : {}")?;
    let takes = (*image.pe.derva::<u64>(step)? - image.base) as u32;
    ensure!(
        image.calls(takes)?.contains(&disconnect),
        "the job at {step:#x} does not call {disconnect:#x}"
    );
    Ok([provide, step, disconnect, job_model(image, takes)?])
}

/// Where the job with this step has its DataModel. It first takes hold of that, by the count behind the
/// pointer.
fn job_model(image: &Image, step: u32) -> Result<u32> {
    let code = image.whole(step)?;
    let mut fields = (code.iter())
        .filter(|i| i.code() == Code::Mov_r64_rm64)
        .map(|i| i.memory_displacement32())
        .filter(|field| (0x100..0x1000).contains(field));
    let count = fields.next().context("the job has no DataModel")?;
    ensure!(
        fields.any(|field| field == count - 8),
        "no pointer to a DataModel before {count:#x}"
    );
    Ok(count - 8)
}

/// See `Render::saves`. Once a second, and only with nothing left to write, the job takes that second
/// off what an end still waits and then calls whoever waits.
fn saves(image: &Image) -> Result<[u32; 6]> {
    let slot = image.class(".?AVDataStoreJob@RBX@@")? + 8 * 8;
    let step = (*image.pe.derva::<u64>(slot)? - image.base) as u32;
    let code = image.whole(step)?;
    let takes = (code.windows(3))
        .position(|w| {
            let codes = [w[0].code(), w[1].code(), w[2].code()];
            codes
                == [
                    Code::Movsd_xmm_xmmm64,
                    Code::Subsd_xmm_xmmm64,
                    Code::Movsd_xmmm64_xmm,
                ]
                && w[0].memory_displacement32() == w[2].memory_displacement32()
        })
        .with_context(|| format!("{step:#x} counts no seconds"))?;
    let (before, after) = code.split_at(takes);
    let service = after[0].memory_base();
    let of = |code, base| move |i: &&Instruction| i.code() == code && i.memory_base() == base;
    let waits = (before.iter())
        .rfind(of(Code::Cmp_rm8_imm8, service))
        .context("nothing says whether an end waits")?;
    let whom = (after.iter())
        .find(of(Code::Test_rm64_imm32, service))
        .context("nobody is called at the end")?;
    let has = (before.iter())
        .rfind(|i| i.code() == Code::Mov_r64_rm64 && i.op0_register() == service)
        .context("the job has no service")?;
    for call in image.calls(step)? {
        let code = image.whole(call)?;
        if let Some(since) = (code.iter()).find(of(Code::Addsd_xmm_xmmm64, Register::RCX)) {
            let at = [has, since, waits, &after[0], whom].map(|i| i.memory_displacement32());
            ensure!(!at.contains(&0), "{step:#x} reads {at:x?}");
            let [has, since, waits, left, whom] = at;
            return Ok([slot, has, since, waits, left, whom]);
        }
    }
    bail!("{step:#x} does not look once a second");
}

/// Both plugin startup and the closing log name the DataModel kind with `name(state(model))`.
fn model_kind(image: &Image, function: u32) -> Result<u32> {
    let name = image.text("<Invalid StudioGameStateType>")?;
    let calls: Vec<u32> = (image.whole(function)?.iter())
        .filter(|i| i.code() == Code::Call_rel32_64)
        .map(|i| i.near_branch_target() as u32)
        .collect();
    for w in calls.windows(2) {
        if let [get, end, ..] = &image.decode(w[0])?[..]
            && (get.code(), end.code()) == (Code::Mov_r32_rm32, Code::Retnq)
            && get.memory_base() == Register::RCX
            && get.memory_displacement32() != 0
            && (image.decode(w[1])?.iter())
                .any(|i| i.is_ip_rel_memory_operand() && i.ip_rel_memory_address() as u32 == name)
        {
            return Ok(get.memory_displacement32());
        }
    }
    bail!("nothing says what a DataModel is at {function:#x}")
}

/// See `Render::closing_wait`. The lock of a scope is let go behind a step from the DataModel to its
/// arbiter. The end finds that scope and who came in with it where the backend looks.
fn closing_wait(image: &Image) -> Result<[u32; 3]> {
    let [context, manager, ..] = closing(image)?;
    let method =
        |slot| anyhow::Ok(image.whole((*image.pe.derva::<u64>(slot)? - image.base) as u32)?);
    let wait = (method(context)?.iter())
        .skip_while(|i| i.code() != Code::Call_rm64 || i.memory_displacement64() != 0x18)
        .find(|i| i.code() == Code::Call_rel32_64)
        .context("nothing waits behind the lock")?
        .near_branch_target() as u32;
    let start = image.user("[FLog::TaskSchedulerRun] JobStart %s")?;
    let told = image.users("Attempting to lock a DataModel within a blockingCall")?;
    let take = (told.into_iter())
        .find(|f| image.calls(*f).is_ok_and(|c| !c.contains(&start)))
        .context("nothing only locks a DataModel")?;
    let scope = image.whole(hold(image)?[1])?;
    let give = (scope.windows(2))
        .find(|w| w[0].mnemonic() == Mnemonic::Add && w[1].code() == Code::Call_rel32_64)
        .context("a scope lets go of no lock")?[1]
        .near_branch_target() as u32;
    let has = |code: &[Instruction], at| code.iter().any(|i| i.memory_displacement64() == at);
    ensure!(
        has(&method(manager + 8)?, 0x38) && has(&scope, 0x20) && has(&scope, 0x18),
        "a scope of {give:#x} lies elsewhere"
    );
    Ok([wait, take, give])
}

/// The stop token getter looks up the task by key and copies the shared pointer at 0x20.
fn close_place(image: &Image) -> Result<[u32; 4]> {
    let close = image.user("AssetDataModelManager failed to close place in ClosePlace.")?;
    let token = image.known("close_place.token")?.unmoved()?;
    Ok([
        close,
        prologue(image, close)?.into(),
        image.refers(token, 0x9)?,
        image.refers(token, 0x10)?,
    ])
}

/// See `Render::settings_queue`. The store names the queue and hands the name on with the room.
fn settings_queue(image: &Image) -> Result<[u32; 2]> {
    let name = image.text("UserSettingsQueue2")?;
    let code = image.whole(image.user("UserSettingsQueue2")?)?;
    let mut behind = (code.iter())
        .skip_while(|i| {
            !i.is_ip_rel_memory_operand() || i.ip_rel_memory_address() != u64::from(name)
        })
        .skip_while(|i| i.op0_register() != Register::R9D);
    let room = behind.next().context("the queue has no room")?;
    ensure!(
        room.code() == Code::Lea_r32_m && room.memory_displacement32() == 32
            || room.code() == Code::Mov_r32_imm32 && room.immediate32() == 32,
        "the queue has other room than 32"
    );
    let call = behind
        .find(|i| i.code() == Code::Call_rel32_64)
        .context("nothing makes the queue")?;
    let queue = call.near_branch_target() as u32;
    Ok(match prologue(image, queue) {
        Ok(n) if n >= 14 => [queue, n.into()],
        // A RIP-relative load can occur within the first 14 bytes.
        _ => [call.ip32(), call.len() as u32],
    })
}

/// See `Render::package_version`. The bridge reads the request and the callback at the offsets that
/// Studio's own functions show here.
fn package_version(image: &Image) -> Result<[u32; 4]> {
    let shows = |code: &[Instruction], offsets: [u64; 2]| {
        offsets.iter().all(|&at| {
            (code.iter()).any(|i| i.mnemonic() == Mnemonic::Lea && i.memory_displacement64() == at)
        })
    };
    let failed = "Studio.App.PackageUtilities.GoToRevisionError1";
    let (refused, name) = (image.user(failed)?, u64::from(image.text(failed)?));
    let code = image.whole(refused)?;
    ensure!(
        shows(&code, [0x28, 0x48]),
        "{refused:#x} has its callbacks elsewhere"
    );
    let reason = (code.iter())
        .skip_while(|i| !i.is_ip_rel_memory_operand() || i.ip_rel_memory_address() != name)
        .find(|i| i.code() == Code::Call_rel32_64)
        .context("nothing says why a version did not come")?
        .near_branch_target() as u32;
    let set = image.user("Studio.App.PackageService.SetPackageVersionError1")?;
    let mut owns = image.users("Studio.App.PackageService.PackageAPIError.NotAPackage")?;
    owns.retain(|&f| f != set && (image.whole(f)).is_ok_and(|code| shows(&code, [0x20, 0x40])));
    let method = |at: u32| -> Option<u32> {
        let first = image.pe.derva::<u64>(at).ok()?.checked_sub(image.base)?;
        u32::try_from(first).ok().filter(|&f| image.is_code(f))
    };
    let mut methods: Vec<u32> = (image.whole(set)?.iter())
        .filter(|i| i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand())
        .map(|i| i.ip_rel_memory_address() as u32)
        .filter(|&at| {
            method(at)
                .and_then(|f| image.calls(f).ok())
                .is_some_and(|calls| calls.iter().any(|f| owns.contains(f)))
        })
        .collect();
    methods.dedup();
    let [methods] = methods[..] else {
        bail!("{methods:x?} are callbacks of SetPackageVersion");
    };
    Ok([refused, prologue(image, refused)?.into(), reason, methods])
}

/// See `Render::interface`.
fn interface(image: &Image) -> Result<[u32; 2]> {
    let start = image.user("HACK_DO_NOT_START_STARTER_SCRIPT")?;
    Ok([start, prologue(image, start)?.into()])
}

/// See `Render::task`. A launch loads what runs fibers, then a closure's code, which leads to
/// `begin`, and hands them on.
fn task(image: &Image) -> Result<[u32; 5]> {
    let begin = image.user("Tasks: Task initialized on non-fiber")?;
    let begins = |f: u32| image.calls(f).is_ok_and(|calls| calls.contains(&begin));
    for launch in image.users("Tasks: Promise getFuture() called multiple times")? {
        let code = image.whole(launch)?;
        let Some(at) = code.iter().position(|i| {
            i.code() == Code::Lea_r64_m
                && i.op0_register() == Register::R8
                && i.is_ip_rel_memory_operand()
                && (image.calls(i.ip_rel_memory_address() as u32))
                    .is_ok_and(|calls| calls.into_iter().any(begins))
        }) else {
            continue;
        };
        let lane = (code[..at].iter())
            .rfind(|i| i.code() == Code::Mov_r64_rm64 && i.is_ip_rel_memory_operand())
            .context("a task runs on nothing")?;
        let next: Vec<u32> = (code[at..].iter())
            .filter(|i| i.code() == Code::Call_rel32_64)
            .map(|i| i.near_branch_target() as u32)
            .collect();
        if let [wrap, start, detach, ..] = next[..] {
            return Ok([
                begin,
                lane.ip_rel_memory_address() as u32,
                wrap,
                start,
                detach,
            ]);
        }
    }
    bail!("nothing launches a task")
}

/// See `Render::debugger_end`.
fn debugger_end(image: &Image) -> Result<[u32; 2]> {
    let at = |class: &str| anyhow::Ok(image.class(class)? + 44 * 8);
    let method = |slot| anyhow::Ok((*image.pe.derva::<u64>(slot)? - image.base) as u32);
    let slot = at(".?AVRemoteDebuggerServer@Scripting@RBX@@")?;
    let calls = image.calls(method(slot)?)?;
    let [base, _, _, _, let_go] = calls[..] else {
        bail!("{slot:#x} calls {calls:x?}");
    };
    ensure!(
        base == method(at(".?AVInstance@RBX@@")?)?,
        "{slot:#x} does not bring a provider"
    );
    Ok([slot, let_go])
}

/// See `Render::debugger_heard`.
fn debugger_heard(image: &Image) -> Result<[u32; 2]> {
    let heard = image.user(
        "[FLog::StudioDebuggerV2] DebuggerConnection(%p): Service provider changed (old %p, new %p)",
    )?;
    Ok([heard, prologue(image, heard)?.into()])
}

/// The texture manager adds the wait to the time, asks for the picture's priority and queues it.
fn picture_retry(image: &Image) -> Result<[u32; 6]> {
    let code = image.whole(image.user("Reload failed after several retries")?)?;
    let one = |mut found: Vec<u32>, what: &str| {
        ensure!(found.len() == 1, "{} {what}", found.len());
        Ok(found.remove(0))
    };
    let waits = code.windows(4).filter(|w| {
        w[0].mnemonic() == Mnemonic::Cvtsi2sd
            && w[2].mnemonic() == Mnemonic::Addsd
            && w[3].code() == Code::Movsd_xmmm64_xmm
            && w[3].memory_base() == Register::RSP
    });
    let mut waits = waits.map(|w| (w[3].ip(), w[3].memory_displacement32()));
    let (scheduled, until) = waits.next().context("no wait before another request")?;
    ensure!(
        waits.next().is_none(),
        "multiple waits before another request"
    );
    let passed = |w: &[Instruction]| {
        w[0].mnemonic() == Mnemonic::Lea
            && w[0].op0_register() == Register::R9
            && w[0].memory_base() == Register::RSP
            && w[0].memory_displacement32() == until
    };
    let pass = code
        .windows(1)
        .find(|w| w[0].ip() > scheduled && passed(w))
        .context("nothing waits until then")?[0]
        .ip();
    // Bit 14 of a request asks for the picture as it was uploaded.
    let originals = code.windows(3).filter(|w| {
        w[0].code() == Code::Cmp_rm8_imm8
            && w[0].memory_base() == Register::RSP
            && w[0].immediate8() == 0
            && w[1].mnemonic() == Mnemonic::Je
            && w[2].mnemonic() == Mnemonic::Bts
            && w[2].immediate8() == 14
    });
    let original = one(
        originals.map(|w| w[0].memory_displacement32()).collect(),
        "requests for an original",
    )?;
    // An answer leaves its reason in the picture if both have the same number.
    let numbers = code.windows(4).filter(|w| {
        w[0].code() == Code::Mov_rm8_r8
            && w[0].op1_register() == Register::AL
            && w[1].code() == Code::Mov_r32_rm32
            && w[1].memory_base() == w[0].memory_base()
            && w[2].code() == Code::Mov_r32_rm32
            && w[3].mnemonic() == Mnemonic::Cmp
            && w[3].op0_register() == w[1].op0_register()
            && w[3].op1_register() == w[2].op0_register()
    });
    let (picture, numbers): (Vec<_>, Vec<_>) = numbers
        .map(|w| (w[1].memory_base(), w[1].memory_displacement32()))
        .unzip();
    let number = one(numbers, "numbers of a picture")?;
    let queued = code.windows(3).filter(|w| {
        (scheduled..pass).contains(&w[1].ip())
            && w[0].code() == Code::Mov_r64_rm64
            && w[0].op0_register() == Register::RCX
            && w[0].op1_register() == picture[0]
            && w[1].is_call_near()
            && w[2].mnemonic() == Mnemonic::Lea
            && w[2].op0_register() == Register::R8
            && w[2].memory_base() == picture[0]
    });
    let queue = one(
        queued.map(|w| w[1].ip32()).collect(),
        "pictures queued again",
    )?;
    // Several functions compare these texts. This one also sorts a request that failed without any.
    let mut failed = Vec::new();
    for user in image.users("Request failed")? {
        failed.extend(image.calls(user)?);
    }
    let mut sort = image.users("Asset content representation is being generated")?;
    sort.retain(|f| failed.contains(f));
    sort.dedup();
    let sort = one(sort, "functions sort the answers")?;
    let mut answers = Vec::new();
    for caller in image.callers(sort)? {
        for w in image.whole(caller)?.windows(2) {
            if w[0].is_call_near()
                && w[0].near_branch_target() as u32 == sort
                && w[1].code() == Code::Mov_r32_rm32
                && w[1].memory_base() == Register::RSI
            {
                answers.push([w[0].ip32(), w[1].memory_displacement32()]);
            }
        }
    }
    let [[answer, numbered]] = answers[..] else {
        bail!("{} calls sort an answer with a text", answers.len());
    };
    Ok([queue, until, original, number, answer, numbered])
}

/// Both upload paths build a success and a failure callback. Check the
/// capture sizes and alignment and that all four call the same constructor.
fn pack_replies(image: &Image) -> Result<[u32; 4]> {
    let mut replies = Vec::new();
    let mut make = None;
    for caller in image.users(
        "Failed to upload TexturePack (Reason: {}). PBR textures may not be visible in game.",
    )? {
        for w in image.whole(caller)?.windows(5) {
            if w[0].mnemonic() == Mnemonic::Lea
                && w[0].op0_register() == Register::R9
                && w[1].code() == Code::Mov_r32_imm32
                && w[1].op0_register() == Register::EDX
                && matches!(w[1].immediate32(), 0x1a8 | 0x1c8)
                && w[2].code() == Code::Mov_r32_imm32
                && w[2].op0_register() == Register::R8D
                && w[2].immediate32() == 8
                && w[3].mnemonic() == Mnemonic::Lea
                && w[3].op0_register() == Register::RCX
                && w[4].is_call_near()
            {
                let target = w[4].near_branch_target();
                ensure!(
                    *make.get_or_insert(target) == target,
                    "different texture reply constructors"
                );
                replies.push(w[4].ip32());
            }
        }
    }
    let [a, b, c, d] = replies[..] else {
        bail!("{} texture pack replies", replies.len());
    };
    Ok([a, b, c, d])
}

/// The install path gives both the model map lookup and its erase by key.
/// Find the lookup in the path that adds a model and locks its weak self.
fn texture_packs(image: &Image, unlock: u32) -> Result<[u32; 2]> {
    let full = "Out of arbiter nodes: Increase the FInt::TaskSchedulerMaxNumOfArbiters value";
    let mut registered = false;
    for job in image.users(full)? {
        registered |= image
            .whole(job)?
            .iter()
            .any(|i| i.code() == Code::Xchg_rm8_r8 && i.memory_displacement32() == 0x170);
    }
    ensure!(registered, "no scheduler registration flag");
    let install = image.user(
        "[FLog::TexturePackGenerator] Installed texture pack by asset ID: instance={} address={}",
    )?;
    let lookup = image.nth_call(install, 0)?;
    let code = image.whole(install)?;
    let mut erase = code.windows(10).filter(|w| {
        w[0].code() == Code::Mov_r64_rm64
            && w[0].memory_displacement32() == 0x30
            && w[1].code() == Code::Cmp_rm64_r64
            && w[1].memory_displacement32() == 0x28
            && w[2].mnemonic() == Mnemonic::Jne
            && w[3].code() == Code::Cmp_rm64_imm8
            && w[3].memory_displacement32() == 0x50
            && w[3].immediate8() == 0
            && w[4].mnemonic() == Mnemonic::Jne
            && w[5].code() == Code::Mov_r64_rm64
            && w[5].memory_displacement32() == 0x18
            && w[9].is_call_near()
    });
    let remove = erase.next().context("no empty texture pack queue")?[9].near_branch_target();
    ensure!(erase.next().is_none(), "multiple texture erase calls");
    let mut add = None;
    for caller in image.callers(lookup)? {
        let path = image.whole(caller)?;
        if !path
            .iter()
            .any(|i| i.is_call_near() && i.near_branch_target() as u32 == unlock)
            || !path
                .iter()
                .any(|i| i.mnemonic() == Mnemonic::Lea && i.memory_displacement32() == 0x58)
        {
            continue;
        }
        for w in path.windows(10) {
            if w[0].mnemonic() == Mnemonic::Lea
                && w[0].op0_register() == Register::RCX
                && w[0].memory_displacement32() == 0xc8
                && w[1].mnemonic() == Mnemonic::Lea
                && w[1].op0_register() == Register::R8
                && w[3].is_call_near()
                && w[3].near_branch_target() as u32 == lookup
                && w[9].code() == Code::Mov_r64_rm64
                && w[9].memory_displacement32() == 0x200
            {
                ensure!(
                    add.replace(w[3].ip() as u32).is_none(),
                    "multiple texture inserts"
                );
            }
        }
    }
    Ok([add.context("no texture insert")?, remove as u32])
}

/// Both kinds of GetProductInfo enqueue the same closure. Studio moves it to the
/// task's stack, invokes it and destroys it there. The answer holds an optional
/// shared pointer and an optional string. Match the setter by both presence flags.
fn product_answer(image: &Image) -> Result<[u32; 2]> {
    let name = "MarketplaceService::getProductInfo - GetDeveloperProductInfo";
    let text = image.text(name)?;
    let code = image.whole(image.user(name)?)?;
    // A small helper before enqueue may be inlined. The others have no fourth call.
    let start = code
        .iter()
        .skip_while(|i| !i.is_ip_rel_memory_operand() || i.ip_rel_memory_address() as u32 != text)
        .filter(|i| i.is_call_near())
        .take(5)
        .find_map(|i| image.nth_call(i.near_branch_target() as u32, 3).ok())
        .context("no product task")?;
    let task = image.nth_call(image.lea_into(start, Register::R8)?, 1)?;
    let code = image.whole(task)?;
    let mut closures = code.windows(8).filter(|w| {
        [0, 3, 6].into_iter().all(|n: usize| {
            w[n].mnemonic() == Mnemonic::Lea
                && w[n].op0_register() == Register::RCX
                && w[n].memory_base() == Register::RSP
                && w[n].memory_displacement32() == w[0].memory_displacement32()
                && w[n + 1].is_call_near()
        })
    });
    let call = closures.next().context("no call on the product closure")?[4];
    ensure!(closures.next().is_none(), "multiple product closures");
    let wait = call.near_branch_target() as u32;
    let body = image.whole(wait)?;
    let ready = image.whole(image.lea_into(wait, Register::R8)?)?;
    let flag = |code: &[Instruction], at| {
        code.iter().any(|i| {
            i.code() == Code::Cmp_rm8_imm8 && i.memory_displacement32() == at && i.immediate8() == 0
        })
    };
    // The weak DataModel is locked by reading its control block, testing
    // for null, then reading its strong count.
    let model = body.windows(4).any(|w| {
        w[0].code() == Code::Mov_r64_rm64
            && w[0].memory_displacement32() == 0x58
            && w[1].mnemonic() == Mnemonic::Test
            && w[2].mnemonic() == Mnemonic::Je
            && w[3].code() == Code::Mov_r32_rm32
            && w[3].memory_displacement32() == 8
            && w[3].memory_base() == w[0].op0_register()
    });
    ensure!(
        flag(&body, 0x28)
            && flag(&body, 0x20)
            && (flag(&ready, 0x58)
                || ready.windows(2).any(|w| {
                    w[0].mnemonic() == Mnemonic::Xor
                        && w[0].op0_register() == Register::EAX
                        && w[0].op1_register() == Register::EAX
                        && w[1].code() == Code::Cmp_rm8_r8
                        && w[1].op1_register() == Register::AL
                        && w[1].memory_displacement32() == 0x58
                }))
            && model,
        "product task fields changed"
    );
    let lock = image.nth_call(wait, 1)?;
    let mut setter = None;
    for f in image.users("Tasks: Promise setValue() called multiple times")? {
        let code = image.whole(f)?;
        if !flag(&code, 0x58)
            || !code.iter().any(|i| {
                i.code() == Code::Cmp_rm32_imm8
                    && i.memory_displacement32() == 0x60
                    && i.immediate8to32() == 2
            })
        {
            continue;
        }
        if let [take, leave, _, copy, release, ..] = image.calls(f)?[..]
            && take == lock
            && leave == release
        {
            let copy = image.whole(copy)?;
            if flag(&copy, 0x10) && flag(&copy, 0x20) {
                ensure!(setter.replace(f).is_none(), "ambiguous product answer");
            }
        }
    }
    Ok([call.ip32(), setter.context("no product answer")?])
}

/// AppBridge::updateDataModel looks up VRService and, if present, connects its property signal
/// to the bridge. It destroys the temporary connection straight away, as for the service before.
fn vr_listener(image: &Image, free: u32) -> Result<(Option<u32>, Option<[u32; 2]>)> {
    let replace = image.user("[FLog::SingleSurfaceApp] finished replaceCurrentDataModel")?;
    let bridge = image.nth_call(replace, 6)?;
    let update = image.nth_call(bridge, 7)?;
    let code = image.whole(update)?;
    let lea = |i: &Instruction, reg| i.mnemonic() == Mnemonic::Lea && i.op0_register() == reg;
    let mut listeners = code.windows(12).filter(|w| {
        [0usize, 2, 9, 11].into_iter().all(|n| w[n].is_call_near())
            && w[4].mnemonic() == Mnemonic::Je
            && lea(&w[5], Register::RCX)
            && w[5].memory_base() == Register::RAX
            && w[5].memory_displacement32() == 0x40
            && lea(&w[7], Register::R8)
            && lea(&w[8], Register::RDX)
            && lea(&w[10], Register::RCX)
            && w[10].memory_base() == w[8].memory_base()
            && w[10].memory_displacement32() == w[8].memory_displacement32()
            && w[11].near_branch_target() == w[0].near_branch_target()
    });
    if let Some(w) = listeners.next() {
        ensure!(listeners.next().is_none(), "multiple VR listeners");
        return Ok((Some(w[9].ip32()), None));
    }

    // Inlined: if the service is absent, skip the entire subscription. Otherwise
    // the bridge in r14 goes into the last word of the new slot. Follow the
    // signal body into connect and the returned weak reference into its release.
    use Register::{ECX, R8, R14, RAX, RCX, RDI, RDX};
    let mut inline = code.windows(46).filter(|w| {
        let field = |i: usize, base, offset| {
            w[i].memory_base() == base && w[i].memory_displacement32() == offset
        };
        w[0].is_call_near()
            && w[1].mnemonic() == Mnemonic::Test
            && w[1].op0_register() == RAX
            && w[1].op1_register() == RAX
            && w[2].mnemonic() == Mnemonic::Je
            && w[2].near_branch_target() == w[45].next_ip()
            && lea(&w[3], RDI)
            && field(3, RAX, 0x40)
            && w[10].code() == Code::Mov_r32_imm32
            && w[10].op0_register() == ECX
            && w[10].immediate32() == 48
            && w[11].is_call_near()
            && w[28].code() == Code::Mov_rm64_r64
            && field(28, RAX, 40)
            && w[28].op1_register() == R14
            && w[29].mnemonic() == Mnemonic::Mov
            && w[29].op0_register() == R8
            && w[29].op1_register() == RAX
            && lea(&w[30], RDX)
            && w[31].code() == Code::Mov_r64_rm64
            && w[31].op0_register() == RCX
            && field(31, RDI, 0)
            && w[32].is_call_near()
            && w[38].code() == Code::Mov_r64_rm64
            && w[38].op0_register() == RCX
            && field(38, w[30].memory_base(), w[30].memory_displacement32())
            && w[42].mnemonic() == Mnemonic::Xadd
            && field(42, RCX, 4)
            && w[45].is_call_near()
            && w[45].near_branch_target() == u64::from(free)
    });
    let w = inline.next().context("no VRService subscription")?;
    ensure!(inline.next().is_none(), "multiple inlined VR listeners");
    Ok((None, Some([w[0].ip32(), w[32].ip32()])))
}

/// ScriptDebuggerService subscribes to stopped and continued together. The
/// stopped listener copies two strings. The continued one copies a thread list.
fn debugger_pause(image: &Image, model: u32) -> Result<([[u32; 2]; 5], [u32; 3])> {
    let service = image.class(".?AVScriptDebuggerService@Scripting@RBX@@")?;
    let bind = (*image.pe.derva::<u64>(service + 44 * 8)? - image.base) as u32;
    let callbacks: Vec<_> = image
        .whole(bind)?
        .iter()
        .filter(|i| i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand())
        .map(|i| i.ip_rel_memory_address() as u32)
        .filter(|&p| image.is_code(p))
        .collect();
    let [stopped, threads] = callbacks[..] else {
        bail!("different debugger subscriptions")
    };
    let calls = image.calls(stopped)?;
    ensure!(
        calls.len() >= 3
            && calls[0] == calls[1]
            && image
                .whole(stopped)?
                .iter()
                .take(20)
                .any(|i| i.mnemonic() == Mnemonic::Lea
                    && i.memory_base() == Register::RCX
                    && i.memory_displacement32() == 0x28),
        "different debugger listener"
    );
    let resumed = image.nth_call(threads, 0)?;
    ensure!(
        image.callers(resumed)? == [threads],
        "different continued listener"
    );

    // Breakpoints and both kinds of errors pass through the same two checks.
    // Only the caught error path also looks up the thread's DataModel.
    let message = image.user("Debugger is out of Luau stack space in error handling")?;
    let mut listeners = image.callers(message)?;
    listeners.retain(|&f| image.nth_call(f, 2).ok() == Some(message));
    let [error] = listeners[..] else {
        bail!("no single error listener")
    };
    let calls = image.calls(error)?;
    let [first, second, _, context, ..] = calls[..] else {
        bail!("different error handling")
    };
    let points = image.users("Breakpoint %s:%d ignored: can't break in non-yieldable code")?;
    let errors = image.users("Error occurred, no output from Luau.")?;
    let [thread] = image.calls(context)?[..] else {
        bail!("different thread accessor")
    };
    let mut breakpoints = Vec::new();
    let mut exceptions = Vec::new();
    for f in image.callers(second)? {
        let c = image.calls(f)?;
        if c.starts_with(&[first, second]) && points.contains(&f) {
            breakpoints.push(f);
        }
        if c.starts_with(&[thread, model])
            && c.get(3..5) == Some(&[first, second][..])
            && c.iter().any(|t| errors.contains(t))
        {
            exceptions.push(f);
        }
    }
    let (&[point], &[caught]) = (&breakpoints[..], &exceptions[..]) else {
        bail!("different debugger stops")
    };

    let server = image.users("Debugger server has not been initialized yet")?;
    let mut steps = image.users("stepOut")?;
    let into = image.users("stepIn")?;
    steps.retain(|&f| {
        into.contains(&f)
            && image
                .calls(f)
                .is_ok_and(|c| c.iter().any(|t| server.contains(t)))
    });
    let [step] = steps[..] else {
        bail!("no single debugger resume")
    };
    ensure!(
        image
            .whole(step)?
            .iter()
            .take(16)
            .any(|i| i.code() == Code::Mov_r32_rm32
                && i.memory_base() == Register::RCX
                && i.memory_displacement32() == 8),
        "different step argument"
    );
    let locals = image.user("Debugger is out of Luau stack space in a fetch for locals")?;
    let globals = image.user("Debugger is out of Luau stack space in a fetch for globals")?;
    let info = image.nth_call(locals, 0)?;
    ensure!(
        image.nth_call(globals, 2)? == info,
        "different debugger stack readers"
    );
    let mut hooks = [[0; 2]; 5];
    for (site, at) in hooks
        .iter_mut()
        .zip([stopped, resumed, point, error, caught])
    {
        *site = [at, prologue(image, at)?.into()];
    }
    Ok((hooks, [step, context, info]))
}

/// For each of two signals: find the debugger connection, subscribe, append the slot,
/// disconnect the moved-from temporary and release its weak reference.
fn debugger_signals(image: &Image) -> Result<[u32; 4]> {
    for add in image.users("Not expecting duplicate debuggerConnectionId.")? {
        for f in image.calls(add)? {
            let calls = image.calls(f)?;
            if calls.len() != 10 || calls[0] != calls[5] || calls[2..5] != calls[7..] {
                continue;
            }
            let code = image.whole(f)?;
            let twice = |op, offset| {
                code.iter()
                    .filter(|i| i.mnemonic() == op && i.memory_displacement32() == offset)
                    .count()
                    == 2
            };
            // The address is taken either once on entry or twice when growing the vector.
            let list = code
                .iter()
                .filter(|i| i.mnemonic() == Mnemonic::Lea && !i.is_ip_rel_memory_operand())
                .map(Instruction::memory_displacement32)
                .find(|&at| twice(Mnemonic::Mov, at + 8) && twice(Mnemonic::Cmp, at + 16))
                .context("no debugger subscriptions")?;
            ensure!(
                twice(Mnemonic::Xadd, 4)
                    && code
                        .iter()
                        .filter(|i| i.code() == Code::Add_rm64_imm8
                            && i.op0_kind() == OpKind::Memory
                            && i.immediate8() == 8)
                        .count()
                        == 2,
                "unknown debugger subscription layout"
            );
            return Ok([f, prologue(image, f)?.into(), list, calls[4]]);
        }
    }
    bail!("no debugger signal pair")
}

/// See `Render::ended`. The debugger has a signal for a connection that begins and one for an end.
/// What listens to the first puts it in lists, and leaves one of them out when it hears the second.
fn ended(image: &Image) -> Result<([[u32; 3]; 3], u32, [u32; 2])> {
    let method = |vftable: u32, n: u32| {
        anyhow::Ok((*image.pe.derva::<u64>(vftable + n * 8)? - image.base) as u32)
    };
    // `lea rcx,[object+signal]; call` and the next code it loads: what listens there. That calls one more.
    let listens = |f: u32| -> Result<Vec<(u32, u32)>> {
        let (mut signal, mut out) = (None, Vec::new());
        let code = image.whole(f)?;
        for (n, w) in code.windows(2).enumerate() {
            let [i, next] = w else { unreachable!() };
            // The second signal's address can be held in a register across the first call.
            if i.mnemonic() == Mnemonic::Mov
                && i.op0_register() == Register::RCX
                && i.op1_register().is_gpr64()
                && next.is_call_near()
                && let Some(src) = code[..n]
                    .iter()
                    .rfind(|k| k.op0_register().full_register() == i.op1_register())
                && src.mnemonic() == Mnemonic::Lea
                && !src.is_ip_rel_memory_operand()
            {
                signal = Some(src.memory_displacement32());
            }
            if i.mnemonic() != Mnemonic::Lea {
                continue;
            }
            if i.is_ip_rel_memory_operand() {
                let code = i.ip_rel_memory_address() as u32;
                if image.is_code(code)
                    && let Some(signal) = signal.take()
                    && let Some(&does) = image.calls(code)?.first()
                {
                    out.push((signal, does));
                }
            } else if i.op0_register() == Register::RCX && next.mnemonic() == Mnemonic::Call {
                signal = Some(i.memory_displacement32());
            }
        }
        Ok(out)
    };
    // What a function calls with something at an offset of an object, or a pointer there, as the first argument.
    let given = |f: u32, kind: Mnemonic| -> Result<Vec<(u32, u32)>> {
        let (mut at, mut out) = (None, Vec::new());
        for i in image.whole(f)? {
            let local = matches!(
                i.memory_base(),
                Register::RSP | Register::RBP | Register::RIP
            );
            if i.mnemonic() == kind
                && i.op0_register() == Register::RCX
                && i.op1_kind() == OpKind::Memory
                && !local
            {
                at = Some(i.memory_displacement32());
            } else if kind == Mnemonic::Lea
                && i.code() == Code::Add_rm64_imm32
                && i.op0_register() == Register::RCX
            {
                at = Some(i.immediate32());
            } else if i.mnemonic() == Mnemonic::Call
                && let Some(at) = at.take()
                && i.op0_kind() == OpKind::NearBranch64
            {
                out.push((i.near_branch_target() as u32, at));
            }
        }
        Ok(out)
    };
    let of = |given: &[(u32, u32)], f: u32| -> Vec<u32> {
        given.iter().filter(|g| g.0 == f).map(|g| g.1).collect()
    };

    let points = image.class(".?AVMetaBreakpointManager@Studio@RBX@@")?;
    let mut listeners = image.calls(method(points, 44)?)?.into_iter().map(listens);
    let [(begins, begin), (ends, end)] = listeners
        .find_map(|l| l.ok()?.try_into().ok())
        .context("nothing listens to the debugger's connections")?;
    let (puts, erases) = (given(begin, Mnemonic::Lea)?, given(end, Mnemonic::Lea)?);
    let forgotten = puts
        .iter()
        .flat_map(|(put, _)| erases.iter().map(move |(erase, _)| (*put, *erase)));
    let (put, erase, points) = forgotten
        .filter_map(|(put, erase)| {
            let (mut all, some) = (of(&puts, put), of(&erases, erase));
            let known = some.len() > 1 && some.iter().all(|s| all.contains(s));
            all.retain(|a| !some.contains(a));
            (known && all.len() == 1).then(|| (put, erase, all[0]))
        })
        .next()
        .context("the breakpoints forget no connection")?;

    let mut shows = None;
    let into = image.callers(put)?;
    for f in &into {
        for caller in image.callers(*f)? {
            for connects in image.users_of(caller)? {
                let listens = listens(connects)?;
                let at = |signal| listens.iter().find(|l| l.0 == signal).map(|l| l.1);
                if let (Some(first), Some(last)) = (at(begins), at(ends))
                    && first == *f
                    && last != end
                {
                    let list = given(first, Mnemonic::Mov)?
                        .into_iter()
                        .find(|g| into.contains(&g.0));
                    shows = list.map(|(_, list)| (last, list));
                }
            }
        }
    }
    let (shows, shown) = shows.context("what shows the breakpoints forgets no connection")?;
    ensure!(
        image
            .whole(shows)?
            .iter()
            .all(|i| i.memory_displacement32() != shown),
        "{shows:#x} has its list"
    );

    let watcher = image.class(".?AVScriptCloneWatcher@Studio@RBX@@")?;
    // What it has listen takes a node out of one tree and empties one of another.
    // Such functions have their unwind range in parts.
    let takes = |f: u32| {
        image.pieces(f).is_ok_and(|code| {
            code.iter().any(|i| i.mnemonic() == Mnemonic::Dec)
                && code.iter().any(|i| {
                    i.code() == Code::Cmp_rm8_imm8
                        && i.memory_displacement32() == 0x18
                        && i.immediate8() == 1
                })
        })
    };
    let itself = |f: u32| {
        (image.pieces(f))
            .is_ok_and(|code| code.iter().any(|i| i.near_branch_target() == u64::from(f)))
    };
    let trees: Vec<_> = (given(method(watcher, 0)?, Mnemonic::Lea)?.into_iter())
        .filter(|(f, _)| itself(*f))
        .collect();
    let code = image.whole(method(watcher, 44)?)?;
    let hears = (code.iter())
        .filter(|i| i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand())
        .map(|i| i.ip_rel_memory_address() as u32)
        .filter(|&at| image.is_code(at))
        .filter_map(|at| image.calls(at).ok()?.first().copied());
    for (copies, does) in hears.flat_map(|h| {
        image
            .calls(h)
            .unwrap_or_default()
            .into_iter()
            .map(move |f| (h, f))
    }) {
        let code = image.whole(does)?;
        let mut calls = (code.iter())
            .filter(|i| i.code() == Code::Call_rel32_64)
            .map(|i| i.near_branch_target() as u32);
        let Some(extract) = calls.find(|f| takes(*f)) else {
            continue;
        };
        let emptied = given(does, Mnemonic::Lea)?;
        let tree = trees
            .iter()
            .find(|(f, at)| emptied.iter().any(|(g, e)| e == at && g != f));
        let (fell, tree) = tree.context("ScriptCloneWatcher empties no entry")?;
        let hears = |f, list| anyhow::Ok([f, prologue(image, f)?.into(), list]);
        return Ok((
            [
                hears(end, points)?,
                hears(shows, shown)?,
                hears(copies, *tree)?,
            ],
            erase,
            [extract, *fell],
        ));
    }
    bail!("ScriptCloneWatcher takes nothing out")
}

/// See `Render::sides`.
fn sides(image: &Image) -> Result<[[u32; 3]; 2]> {
    let count = image.class(SIDE)?;
    let mut found = Vec::new();
    for makes in image.users_of(count)? {
        for side in image.callers(makes)? {
            for gives in image.callers(side)? {
                let code = image.whole(gives)?;
                // lea side,[streams+at]; cmp qword ptr [side],0
                let has = code.windows(2).find(|w| {
                    w[0].mnemonic() == Mnemonic::Lea
                        && w[0].memory_base() == Register::RCX
                        && w[1].code() == Code::Cmp_rm64_imm8
                        && w[1].memory_base() == w[0].op0_register()
                });
                let itself = (code.iter())
                    .any(|i| i.memory_base() == Register::RCX && i.memory_displacement32() == 0x10);
                if let (Some(has), true) = (has, itself) {
                    let at = has[0].memory_displacement32();
                    found.push([gives, prologue(image, gives)?.into(), at]);
                }
            }
        }
    }
    let found = <[_; 2]>::try_from(found);
    found.map_err(|f| anyhow::anyhow!("{} functions give a side", f.len()))
}

const SIDE: &str = ".?AV?$_Ref_count_obj_alloc3@VMessageStreamDecorator@JsonRpc@RBX@@V?$Allocator@VMessageStreamDecorator@JsonRpc@RBX@@@Detail@RSL@@@std@@";

/// See `Render::stream_close`.
fn stream_close(image: &Image) -> Result<[u32; 2]> {
    let slot = image.class(".?AVMemoryMessageStream@JsonRpc@RBX@@")? + 9 * 8;
    let close = (*image.pe.derva::<u64>(slot)? - image.base) as u32;
    // cmp what,-2; jne: it closes only when asked for all of it
    let first = image.whole(close)?[0];
    ensure!(
        first.mnemonic() == Mnemonic::Cmp && first.immediate8to64() == -2,
        "{close:#x} is not what closes"
    );
    Ok([slot, image.nth_call(close, 0)?])
}

/// See `Render::actions_end`.
fn actions_end(image: &Image) -> Result<[u32; 2]> {
    let slot = image.class(".?AVContextActionService@RBX@@")? + 44 * 8;
    Ok([slot, action_method(image, "UnbindAllActions")?])
}

fn action_method(image: &Image, method: &str) -> Result<u32> {
    let name = image.text(method)?;
    let descriptor = image.user(method)?;
    let code = image.whole(descriptor)?;
    let leas = code
        .iter()
        .filter(|i| i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand());
    (leas.map(|i| i.ip_rel_memory_address() as u32))
        .take_while(|&at| at != name)
        .filter(|&at| image.is_code(at))
        .last()
        .or_else(|| image.lea_into(descriptor, Register::RAX).ok())
        .with_context(|| format!("nothing is registered as {method}"))
}

/// UnbindCoreAction passes its bindings and a copy of the name. The callee makes another
/// copy for the common erase routine, with the index in R8 and the vector in R9.
fn core_actions(image: &Image) -> Result<[u32; 4]> {
    let method = image.whole(action_method(image, "UnbindCoreAction")?)?;
    let calls = method
        .windows(6)
        .find(|w| {
            w[0].mnemonic() == Mnemonic::Lea
                && w[0].memory_base() == Register::RCX
                && w[1].mnemonic() == Mnemonic::Lea
                && w[1].memory_base() == Register::RSP
                && w[2].is_call_near()
                && w[3].op0_register() == Register::RDX
                && w[3].op1_register() == Register::RAX
                && w[4].op0_register() == Register::RCX
                && w[4].op1_register() == w[0].op0_register()
                && w[5].is_call_near()
        })
        .context("no copy of the name passed to unbind")?;
    let copy = calls[2].near_branch_target();
    let unbind = calls[5].near_branch_target() as u32;
    let code = image.whole(unbind)?;
    let fields = code
        .windows(3)
        .find(|w| {
            w[0].is_call_near()
                && w[0].near_branch_target() == copy
                && w[1].mnemonic() == Mnemonic::Lea
                && w[1].op0_register() == Register::R9
                && w[2].mnemonic() == Mnemonic::Lea
                && w[2].op0_register() == Register::R8
                && w[1].memory_base() == w[2].memory_base()
        })
        .context("no core action vector and index")?;
    Ok([
        calls[0].memory_displacement64() as u32,
        fields[1].memory_displacement64() as u32,
        copy as u32,
        unbind,
    ])
}

/// See `Render::pins`.
fn pins(image: &Image) -> Result<Vec<Vec<u32>>> {
    let hears = |class: &str| Ok::<_, anyhow::Error>(image.class(class)? + 59 * 8);
    let sign = hears(".?AVSurfaceGui@RBX@@")?;
    let moved = (*image.pe.derva::<u64>(sign)? - image.base) as u32;
    let mut shown = Vec::new();
    for of in image.calls(moved)? {
        for w in image.whole(of).unwrap_or_default().windows(4) {
            let field = |i: &Instruction, code| {
                (i.code() == code && i.memory_base() == w[0].memory_base())
                    .then(|| i.memory_displacement32())
            };
            // It puts the object there, takes the old count out and puts the new one there.
            if let Some(at) = field(&w[0], Code::Mov_rm64_r64)
                && at > 0x100
                && field(&w[1], Code::Mov_r64_rm64) == Some(at + 8)
                && w[2..]
                    .iter()
                    .any(|i| field(i, Code::Mov_rm64_r64) == Some(at + 8))
            {
                shown.push(at);
            }
        }
    }
    shown.dedup();
    let [shown] = shown[..] else {
        bail!("a sign renews {shown:x?}");
    };
    let mut drags = [0; 2];
    for (to, name) in drags.iter_mut().zip(["BoundingUI", "ReferenceUIInstance"]) {
        // The property's own part of the object, how far it is in, and where that has the pointer.
        let code = image.whole(image.user(name)?)?;
        let used = code
            .iter()
            .filter(|i| i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand())
            .map(|i| i.ip_rel_memory_address() as u32)
            .filter(|at| image.is_code(*at));
        let (mut within, mut field) = (None, None);
        for of in used {
            let code = image.whole(of)?;
            if let [get, ret, ..] = &code[..]
                && get.code() == Code::Mov_r64_rm64
                && get.memory_base() == Register::RCX
                && ret.mnemonic() == Mnemonic::Ret
            {
                field = Some(get.memory_displacement32());
            } else if let Some(whole) = code.iter().find(|i| {
                i.mnemonic() == Mnemonic::Lea
                    && i.memory_base() == Register::RCX
                    && (i.memory_displacement64() as i64) < 0
            }) {
                within = Some(whole.memory_displacement64().wrapping_neg() as u32);
            }
        }
        let (Some(within), Some(field)) = (within, field) else {
            bail!("{name} is not a plain pointer: {within:x?}, {field:x?}");
        };
        *to = within + field;
    }
    let drag = hears(".?AVUIDragDetector@RBX@@")?;
    // The one function that makes a state looks first whether there is one.
    let kind = image.class(".?AV?$_Ref_count_obj2@VDragStartUIState@RBX@@@std@@")?;
    let mut state = Vec::new();
    for of in image.users_of(kind)? {
        state.extend(image.whole(of)?.iter().find_map(|i| {
            (i.code() == Code::Cmp_rm64_imm8 && i.memory_base() == Register::RCX)
                .then(|| i.memory_displacement32())
        }));
    }
    let end = (*image.pe.derva::<u64>(kind)? - image.base) as u32;
    let held = image.whole(end)?;
    let held = held.iter().filter(|i| {
        i.code() == Code::Mov_r64_rm64
            && [Register::RCX, Register::RSI].contains(&i.memory_base())
            && i.memory_displacement32() > 0x10
    });
    state.extend(held.map(|i| i.memory_displacement32() - 8));
    if state.len() != 4 {
        bail!("the state of a drag detector: {state:x?}");
    }
    Ok(vec![
        vec![sign, shown],
        vec![hears(".?AVAdGui@Ads@RBX@@")?, shown],
        vec![drag, drags[0], drags[1]],
        state,
    ])
}

/// The ribbon accepts a weak DataModel pointer on its second base. Two slots later it
/// forwards the ID to the five managers that hold the tools and actions for that model.
fn ribbon_models(image: &Image) -> Result<([u32; 2], u32)> {
    let (_, table) = image
        .vftables(image.text(".?AVStudioPluginRibbonActionHost@@")? - 16)?
        .into_iter()
        .find(|&(at, _)| at == 16)
        .context("no plugin ribbon interface")?;
    let slot = table + 10 * 8;
    let methods = image.pe.derva_slice::<u64>(slot, 3)?;
    let function = |i: usize| (methods[i] - image.base) as u32;
    let register = image.whole(function(0))?;
    let remove = image.whole(function(2))?;
    ensure!(
        register.iter().any(|i| i.mnemonic() == Mnemonic::Xadd
            && i.has_lock_prefix()
            && i.memory_displacement32() == 12)
            && remove
                .iter()
                .filter(|i| matches!(i.code(), Code::Call_rm64 | Code::Jmp_rm64))
                .map(Instruction::memory_displacement32)
                .eq([0x88, 0x60, 0x40, 0x68, 0x68]),
        "unknown ribbon lifecycle"
    );
    // At zero the setter skips the map and indexes an array by game type instead.
    let by_id = register
        .windows(2)
        .find(|w| {
            w[0].code() == Code::Cmp_rm8_imm8
                && w[0].is_ip_rel_memory_operand()
                && w[0].immediate8() == 0
                && w[1].mnemonic() == Mnemonic::Je
                && register.iter().any(|i| {
                    i.ip() == w[1].near_branch_target()
                        && i.mnemonic() == Mnemonic::Lea
                        && i.memory_base() == Register::RBP
                        && i.memory_displacement32() == 0x46
                })
        })
        .map_or(0, |w| w[0].ip_rel_memory_address() as u32);
    Ok(([slot, function(2)], by_id))
}

/// The relay's sixth method inserts a state and moves the two strings into it. Only use
/// the 80-byte layout when the map and its initializers match the inspected Studio build.
fn button_states(image: &Image) -> Result<[u32; 4]> {
    let slot = image.class(".?AVPluginToolbarButtonRelay@@")? + 5 * 8;
    let set = (*image.pe.derva::<u64>(slot)? - image.base) as u32;
    let insert = image.nth_call(set, 4)?;
    let assign = image.nth_call(set, 7)?;
    let rehash = image.nth_call(insert, 2)?;
    // What it writes to the 80 bytes of a record. Where the button has these doesn't matter.
    let record = [0x238, 0x23c, 0x252, 0x25e, 0x26b, 0x28c, 0x2e3];
    image.is(set, "buttons.set")?.same_on(&record)?;
    for (at, name) in [
        (insert, "buttons.insert"),
        (rehash, "buttons.rehash"),
        (assign, "buttons.assign"),
    ] {
        image.is(at, name)?.unmoved()?;
    }
    Ok([insert, prologue(image, insert)?.into(), rehash, assign])
}

/// The action relay's sixth method inserts by DataModel ID just as the button
/// relay does. Here the 120-byte records include a third string and a final flag.
fn action_states(image: &Image, assign: u32) -> Result<[u32; 3]> {
    let assign = if assign == 0 {
        image.value("/render/button_states/3")?
    } else {
        assign
    };
    let slot = image.class(".?AVPluginActionRelay@@")? + 5 * 8;
    let set = (*image.pe.derva::<u64>(slot)? - image.base) as u32;
    let insert = image.nth_call(set, 3)?;
    let rehash = image.nth_call(insert, 2)?;
    let lookup = image.nth_call(insert, 3)?;
    let setter = image.whole(set)?;
    let moves = setter
        .windows(3)
        .filter(|w| {
            w[0].mnemonic() == Mnemonic::Lea
                && w[0].op0_register() == Register::RCX
                && w[2].is_call_near()
                && w[2].near_branch_target() == u64::from(assign)
        })
        .map(|w| w[0].memory_displacement32());
    ensure!(moves.eq([0x50, 0x10, 0x30]), "other action strings");
    let init = image.whole(insert)?;
    let stride =
        |i: &Instruction| i.mnemonic() == Mnemonic::Imul && matches!(i.try_immediate(2), Ok(120));
    // Two writes set the three flags. The three string capacities start at 15.
    let defaults = init
        .iter()
        .filter(|i| i.op0_kind() == OpKind::Memory && i.memory_index() != Register::None)
        .filter_map(|i| Some((i.memory_displacement32(), i.try_immediate(1).ok()?)));
    // Both rehash loops are beyond the first unwind range.
    let rebuild = image.pieces(rehash)?;
    let probes = rebuild
        .iter()
        .filter(|i| i.is_call_near() && i.near_branch_target() == u64::from(lookup));
    ensure!(
        defaults.eq([(8, 1), (10, 1), (0x28, 15), (0x48, 15), (0x68, 15)])
            && init.iter().any(stride)
            && init
                .iter()
                .any(|i| i.code() == Code::Mov_r64_rm64 && i.memory_displacement32() == 0x20)
            && init
                .iter()
                .any(|i| i.code() == Code::Mov_rm8_r8 && i.memory_displacement32() == 0x70)
            && rebuild.iter().any(stride)
            && probes.count() == 2,
        "other action state layout"
    );
    Ok([insert, prologue(image, insert)?.into(), rehash])
}

/// Both pools guard their two indexes with the same mutex as MemStorage. The
/// insertions use different key types but share the same index by numeric ID.
fn intern_tables(image: &Image) -> Result<[u32; 5]> {
    let known = |name| Ok::<_, anyhow::Error>(image.known(name)?.unmoved()?.at);
    // Pools are made alike when they are asked for first. Whoever interns something has its pool.
    let made = image.all("intern.texts")?;
    let made: Vec<u32> = made
        .iter()
        .filter_map(|f| image.refers(f, 0x30).ok())
        .collect();
    let pool = |insert| -> Result<u32> {
        let mut pools = Vec::new();
        for user in image.callers(insert)? {
            let code = image.whole(user)?;
            let reads = code.iter().filter(|i| i.is_ip_rel_memory_operand());
            pools.extend(
                reads
                    .map(|i| i.ip_rel_memory_address() as u32)
                    .filter(|at| made.contains(at)),
            );
        }
        pools.sort_unstable();
        pools.dedup();
        let [pool] = pools[..] else {
            bail!("{} pools beside {insert:#x}", pools.len());
        };
        Ok(pool)
    };
    let strings = pool(known("intern.string")?)?;
    let by_string = known("intern.by_string")?;
    if known("intern.insert").is_ok() {
        return Ok([
            strings,
            pool(known("intern.value")?)?,
            by_string,
            known("intern.by_value")?,
            known("intern.by_id")?,
        ]);
    }

    // Both insertions can instead probe, grow and retry twice. In the value
    // pool that loop moved to a helper, called before the ID index is updated.
    let grows = |insert| {
        let calls = image.calls(insert).ok()?;
        let [a, b, c, d, e, ..] = calls[..] else {
            return None;
        };
        (a == c && c == e && b == d && a != b).then_some(b)
    };
    ensure!(
        grows(image.known("intern.insert")?.at) == Some(by_string),
        "different string insertion"
    );
    let by_id = image.known("intern.by_id")?.at;
    let values = image.value("/render/intern_tables/1")?;
    ensure!(values != strings, "only one intern pool");
    let inserts: Vec<_> = image
        .callers(by_id)?
        .into_iter()
        .filter(|&f| pool(f).ok() == Some(values))
        .collect();
    let [insert] = inserts[..] else {
        bail!("no unique value insertion")
    };
    let code = image.whole(insert)?;
    let id = code
        .windows(2)
        .position(|w| {
            w[0].code() == Code::Lea_r64_m
                && w[0].op0_register() == Register::RCX
                && w[0].memory_displacement32() == 32
                && w[1].is_call_near()
                && w[1].near_branch_target() == u64::from(by_id)
        })
        .context("no ID index at 32")?;
    let key = code[..id]
        .iter()
        .position(|i| {
            i.code() == Code::Lea_r64_m
                && i.memory_displacement32() == 8
                && !matches!(
                    i.memory_base(),
                    Register::RSP | Register::RBP | Register::RIP
                )
        })
        .context("no key index at 8")?;
    let mut rehash = code[key..id]
        .iter()
        .filter(|i| i.is_call_near())
        .filter_map(|i| grows(i.near_branch_target() as u32));
    let by_value = rehash.next().context("no value index")?;
    ensure!(
        rehash.next().is_none() && ![by_string, by_id].contains(&by_value),
        "no distinct value index"
    );
    // shrink_interned reads a pointer, two counts and the slot count. All
    // three rehashes must set up this exact layout on the same table.
    for f in [by_string, by_value, by_id] {
        let code = image.pieces(f)?;
        let mut stores = code.iter().filter(|i| {
            let local = matches!(
                i.memory_base(),
                Register::RSP | Register::RBP | Register::RIP
            );
            i.mnemonic() == Mnemonic::Mov && i.op0_kind() == OpKind::Memory && !local
        });
        let slots = stores.next().context("no slot count")?;
        let field = |i: &Instruction, at, size| {
            i.memory_base() == slots.memory_base()
                && i.memory_displacement32() == at
                && i.memory_size().size() == size
        };
        ensure!(
            field(slots, 16, 4)
                && stores.next().is_some_and(|i| field(i, 0, 8))
                && stores.next().is_some_and(|i| field(i, 8, 8)),
            "different intern table at {f:#x}"
        );
    }
    Ok([strings, values, by_string, by_value, by_id])
}

/// Only use the inspected signal layout and locking protocol. The erase specialization
/// looks up the same string key as Fire and destroys a string and shared_ptr in a 64-byte node.
fn mem_signals(image: &Image) -> Result<[u32; 4]> {
    let known = |name| Ok::<_, anyhow::Error>(image.known(name)?.unmoved()?.at);
    // Bind sets up its slots and attaches a listener to them, Fire delivers to the listeners.
    for name in [
        "signals.bind",
        "signals.fire",
        "signals.slots",
        "signals.attach",
        "signals.deliver",
        "signals.free",
    ] {
        known(name)?;
    }
    image
        .is(image.user("MemStorageGuard")?, "signals.guard")?
        .unmoved()?;
    Ok([
        known("signals.get")?,
        known("signals.try_lock")?,
        known("signals.unlock")?,
        known("signals.erase")?,
    ])
}

fn mem_headers(image: &Image) -> Result<[u32; 2]> {
    let known = |name| Ok::<_, anyhow::Error>(image.known(name)?.unmoved()?.at);
    // Set writes both string maps. RemoveItem touches only the first.
    for name in ["headers.set", "headers.remove", "headers.free"] {
        known(name)?;
    }
    Ok([known("headers.contains")?, known("headers.erase")?])
}

/// The service's change of provider checks for a timer, asks whether it ended
/// and cancels it. Its destructor only drops the shared pointer.
fn expired_timer(image: &Image) -> Result<[u32; 3]> {
    let slot = image.class(".?AVModerationService@RBX@@")?;
    let methods = image.pe.derva_slice::<u64>(slot, 45)?;
    let destructor = image.pieces((methods[0] - image.base) as u32)?;
    let change = image.pieces((methods[44] - image.base) as u32)?;
    let trio = change
        .windows(10)
        .find(|w| {
            [0, 4, 8].into_iter().all(|i| {
                w[i].code() == Code::Lea_r64_m
                    && w[i].op0_register() == Register::RCX
                    && w[i].memory_base() == Register::RDI
                    && w[i].memory_displacement32() == w[0].memory_displacement32()
                    && w[i + 1].is_call_near()
            }) && w[3].mnemonic() == Mnemonic::Je
                && w[7].mnemonic() == Mnemonic::Jne
        })
        .context("no SimpleTimer cleanup")?;
    let field = trio[0].memory_displacement32();
    let cancel = trio[9].near_branch64() as u32;
    let timers = image.nth_call(cancel, 0)?;
    ensure!(
        image.nth_call(trio[5].near_branch64() as u32, 0)? == timers
            && image
                .calls(timers)?
                .contains(&image.user("SimpleTimerMutex")?)
            && destructor.iter().any(|i| i.code() == Code::Mov_r64_rm64
                && i.memory_base() == Register::RDI
                && i.memory_displacement32() == field + 8),
        "unknown SimpleTimer"
    );
    Ok([slot, field, cancel])
}

/// Both ArenaWriter variants start with an empty RapidJSON stack of initial
/// capacity 512. The common destructor deletes the owned allocator but skips
/// the buffer, including when the allocator had no arena and used the heap.
fn arena_writers(image: &Image) -> Result<[u32; 3]> {
    let writer = |kind: &str| {
        let buffer = "V?$GenericStringBuffer@U?$UTF8@D@rapidjson110@@UArenaAllocator@json@RBX@@";
        image.class(&format!(
            ".?AV?$RbxWriterT@V?${kind}@{buffer}@rapidjson110@@U?$UTF8@D@2@U32@UArenaAllocator@json@RBX@@$0A@@rapidjson110@@{buffer}@2@@json@RBX@@"
        ))
    };
    let pretty = writer("PrettyWriter")?;
    let plain = writer("Writer")?;
    let [init] = image.users_of(pretty)?[..] else {
        bail!("no unique ArenaWriter constructor");
    };
    let drop = *image.pe.derva::<u64>(plain)?;
    ensure!(
        drop == *image.pe.derva::<u64>(pretty)?
            && image.whole(init)?.iter().any(|i| {
                i.code() == Code::Mov_rm64_imm32
                    && i.memory_base() == Register::RAX
                    && i.memory_displacement32() == 0x40
                    && i.immediate32to64() == 512
            }),
        "unknown ArenaWriter layout"
    );
    let code = image.whole((drop - image.base) as u32)?;
    let delete = code
        .windows(2)
        .find(|w| {
            w[0].code() == Code::Mov_r64_rm64
                && w[0].memory_base() == Register::RCX
                && w[0].op0_register() == Register::RCX
                && w[0].memory_displacement32() == 0x20
                && w[1].is_call_near()
        })
        .context("no ArenaWriter allocator release")?;
    ensure!(
        !code.iter().any(|i| i.memory_displacement32() == 0x28),
        "ArenaWriter already releases its buffer"
    );
    Ok([pretty, plain, delete[1].near_branch64() as u32])
}

/// After probing the stack and getting the arena, flush constructs the writer.
/// Its first field points to the output stack (initial capacity 256). The
/// inner writer keeps that same pointer just before its own nesting stack.
fn storage_writer(image: &Image, pretty: u32) -> Result<u32> {
    use Register::{RAX, RDI, RDX};
    let flush = image.user(
        "[FLog::LocalStorage] LocalStorage flush: {} entries, {} bytes JSON, {} bytes arena allocated",
    )?;
    let init = image.nth_call(flush, 2)?;
    let code = image.pieces(init)?;
    let field = |i: &Instruction, base, offset| {
        i.memory_base() == base && i.memory_displacement32() == offset
    };
    ensure!(
        code.iter()
            .any(|i| i.is_ip_rel_memory_operand() && i.ip_rel_memory_address() == u64::from(pretty))
            && code.windows(2).any(|w| w[0].code() == Code::Mov_rm64_imm32
                && field(&w[0], RAX, 0x28)
                && w[0].immediate32to64() == 256
                && w[1].code() == Code::Mov_rm64_r64
                && field(&w[1], RDI, 0)
                && w[1].op1_register() == RAX)
            && code.windows(3).any(|w| w[0].code() == Code::Mov_r64_rm64
                && w[0].op0_register() == RDX
                && field(&w[0], RDI, 0)
                && w[2].code() == Code::Mov_rm64_r64
                && field(&w[2], RAX, 0x10)
                && w[2].op1_register() == RDX),
        "unknown LocalStorage output stack"
    );
    image.only_call(flush, init)
}

/// The manager moves the task into a vector and destroys the argument. Its first
/// member is the name, then the two callbacks at 0x20 and 0x50.
fn add_task(image: &Image) -> Result<Vec<u32>> {
    let slot = image.class(".?AVAssetDataModelManager@Studio@RBX@@")? + 2 * 8;
    let register = (*image.pe.derva::<u64>(slot)? - image.base) as u32;
    let push = image.nth_call(register, 0)?;
    let code = image.pieces(push)?;
    let has = |code: &[Instruction], at| {
        code.iter()
            .any(|i| i.mnemonic() == Mnemonic::Lea && i.memory_displacement32() == at)
    };
    let clears = |code: &[Instruction], base| {
        code.iter().any(|i| {
            i.code() == Code::Mov_rm64_imm32
                && i.memory_base() == base
                && i.memory_displacement32() == 0x18
                && i.immediate32to64() == 15
        })
    };
    ensure!(
        has(&code, 0x50) && clears(&code, Register::RDX),
        "different DataModelTask at {push:#x}"
    );
    if has(&code, 0x20) && has(&code, 0x70) {
        return Ok(vec![push, prologue(image, push)?.into()]);
    }

    // The slot now calls the move constructor directly, advances end and
    // destroys the argument it saved in rbx on both paths.
    let code = image.whole(register)?;
    let mov = |i: &Instruction, to, from| {
        i.mnemonic() == Mnemonic::Mov && i.op0_register() == to && i.op1_register() == from
    };
    let field =
        |i: &Instruction, at| i.memory_base() == Register::RDI && i.memory_displacement32() == at;
    let w = code
        .windows(15)
        .find(|w| {
            w[0].code() == Code::Mov_r64_rm64
                && w[0].op0_register() == Register::RDI
                && w[0].memory_base() == Register::RCX
                && w[0].memory_index() == Register::None
                && w[1].mnemonic() == Mnemonic::Mov
                && field(&w[1], 8)
                && w[2].mnemonic() == Mnemonic::Cmp
                && field(&w[2], 16)
                && w[3].mnemonic() == Mnemonic::Je
                && w[5].is_call_near()
                && w[5].near_branch_target() == u64::from(push)
                && w[6].code() == Code::Add_rm64_imm8
                && field(&w[6], 8)
                && w[6].immediate8() == 0x70
                && mov(&w[13], Register::RCX, Register::RBX)
                && w[14].is_call_near()
        })
        .context("no inlined task append")?;
    let drop = w[14].near_branch_target() as u32;
    let destructor = image.pieces(drop)?;
    ensure!(
        code.iter().any(|i| mov(i, Register::RBX, Register::RDX))
            && has(&destructor, 0x20)
            && clears(&destructor, Register::RBX),
        "different task destructor"
    );
    Ok(vec![slot, w[0].memory_displacement32(), drop])
}

/// See `Render::removed`.
fn removed(image: &Image) -> Result<[u32; 3]> {
    let hears = image.user(REMOVED)?;
    let forget = image.user(FORGOTTEN)?;
    // The optional message has the object at 0x18, Destroy at 0x28 and presence at 0x30.
    let code = image.whole(hears)?;
    ensure!(
        [0x18, 0x28, 0x30].iter().all(|at| code
            .iter()
            .any(|i| i.memory_base() == Register::RSI && i.memory_displacement32() == *at)),
        "the message to {hears:#x} is another one"
    );
    Ok([hears, prologue(image, hears)?.into(), forget])
}

/// See `Render::child_added`.
fn child_added(image: &Image) -> Result<[u32; 2]> {
    let hears = image.user(ADDED)?;
    let find = image.nth_call(hears, 1)?;
    ensure!(
        image.calls(image.user(REMOVED)?)?.contains(&find),
        "{hears:#x} looks for no record with {find:#x}"
    );
    let at = image
        .whole(hears)?
        .iter()
        .find(|i| i.is_call_near() && i.near_branch_target() == u64::from(find))
        .context("no call")?
        .ip() as u32;
    let asked = image
        .whole(image.user(GIVEN)?)?
        .iter()
        .find(|i| {
            i.code() == Code::Cmp_rm32_imm8
                && i.memory_base() == Register::RCX
                && i.immediate(1) == 1
        })
        .context("children are given out without a check")?
        .memory_displacement32();
    // Who listens to children: `record + 0x20`, there at 0x40 by the number 2, and at 0x18 of
    // that entry behind a lock at 0x10 by object, with the number of listeners at 0x40.
    let tells = image.whole(image.nth_call(hears, 7)?)?;
    let sends = image.whole(image.user(SENT)?)?;
    let has = |code: &[Instruction], base, at| {
        (code.iter()).any(|i| i.memory_base() == base && i.memory_displacement32() == at)
    };
    ensure!(
        tells
            .windows(3)
            .any(|w| w[0].memory_displacement32() == 0x20
                && has(&tells, w[0].memory_base(), 0x10)
                && w[1].code() == Code::Add_rm64_imm8
                && w[1].immediate(1) == 0x40
                && w[2].code() == Code::Mov_rm32_imm32
                && w[2].immediate(1) == 2)
            && has(&tells, Register::RSI, 0x18)
            && has(&sends, Register::RCX, 0x10)
            && has(&sends, Register::R14, 0x28)
            && has(&sends, Register::RDI, 0x40),
        "other listeners"
    );
    Ok([at, asked])
}

/// The Developer Console shows what was asked of the web in the last 256 minutes, and each minute has
/// some hundred things of a test: headless has the last five seconds. Roblox's reports on the session
/// went out 10,000 bytes in half a minute, less than quick tests write, and now go every five seconds. Every
/// test measured the way to Roblox's machines all over the world and kept their names.
const UNSEEN: [&str; 6] = [
    "HttpAnalyticsMaxHistory",
    "HttpSendStatsEveryXSeconds",
    "AnalyticsDeferredEventIngestEmptyQueueEveryInterval",
    "AnalyticsDeferredEventIngestReportingIntervalSeconds",
    "LmsClientRollout2",
    "SessionHistoryInfoLimit",
];

const REMOVED: &str = "[FLog::StudioDataModelProxy] handleChildRemoved for {}, isDestroying = {}";
const ADDED: &str =
    "[FLog::StudioDataModelProxy] Child is gone in handleChildAdded (expected scenario)";
const GIVEN: &str = "[FLog::StudioDataModelProxy] getSyncedCachedChildren synced size = {}";
const SENT: &str = "[FLog::StudioDataModelProxy] Sending message to {} subscribers";
const FORGOTTEN: &str = "[FLog::StudioDataModelProxy] m_instanceProxyByHandle.size() = {}";

/// Only accepted Execute*ModeAsync calls move their request into a message for the controller.
fn test_post(image: &Image) -> Result<[u32; 2]> {
    let send = image.user("{}: can only be called from the edit DataModel")?;
    let post = image.known("test_post")?.unmoved()?.at;
    ensure!(
        image.callers(post)? == [send],
        "unexpected test request sender"
    );
    Ok([post, prologue(image, post)?.into()])
}

/// See `Render::test_ask`.
fn test_ask(image: &Image) -> Result<[u32; 5]> {
    let ask =
        image.user("Failed to start the test because a previous one is still in progress.")?;
    let code = image.whole(ask)?;
    let test = (code.windows(2))
        .find_map(|w| {
            if w[1].code() != Code::Cmp_rm64_r64 {
                return None;
            }
            if w[0].mnemonic() == Mnemonic::Lea && w[1].memory_base() == w[0].op0_register() {
                return Some(w[0].memory_displacement32());
            }
            // Studio can compare the field directly. It also reads and replaces it on success.
            let same = |i: &Instruction| {
                i.memory_base() == w[1].memory_base()
                    && i.memory_displacement32() == w[1].memory_displacement32()
            };
            (w[1].memory_base() != Register::None
                && code
                    .iter()
                    .any(|i| i.code() == Code::Mov_rm64_r64 && same(i))
                && code
                    .iter()
                    .any(|i| i.code() == Code::Mov_r64_rm64 && same(i)))
            .then(|| w[1].memory_displacement32())
        })
        .with_context(|| format!("{ask:#x} does not look for a test"))?;
    let kind = (code.windows(2))
        .find(|w| {
            w[0].code() == Code::Mov_r32_rm32
                && w[0].op1_kind() == OpKind::Memory
                && w[1].code() == Code::Test_rm32_r32
                && w[1].op0_register() == w[0].op0_register()
        })
        .with_context(|| format!("{ask:#x} does not ask for the kind of a test"))?[0]
        .memory_displacement32();
    Ok([
        ask,
        prologue(image, ask)?.into(),
        test,
        kind,
        run_state(image)?,
    ])
}

/// Where a `RunService` has its state: `IsRunning` only compares that with 1.
fn run_state(image: &Image) -> Result<u32> {
    for user in image.users("IsRunning")? {
        for i in image.whole(user)? {
            let at = i.ip_rel_memory_address() as u32;
            if i.mnemonic() != Mnemonic::Lea || !i.is_ip_rel_memory_operand() || !image.is_code(at)
            {
                continue;
            }
            if let [state, is, end, ..] = &image.pieces(at)?[..]
                && state.code() == Code::Cmp_rm32_imm8
                && (state.memory_base(), state.immediate8()) == (Register::RCX, 1)
                && is.code() == Code::Sete_rm8
                && end.mnemonic() == Mnemonic::Ret
            {
                return Ok(state.memory_displacement32());
            }
        }
    }
    bail!("nothing tells whether a place runs")
}

const STOPS_TEST: &str =
    "[FLog::PlaySoloManager] stopPlaySolo is called when the current data model is edit";
const TELEPORTS: &str = "StudioTeleports-PlaySoloStart";
const STARTED: &str =
    "[FLog::PlaceSessionTaskRegister] PlaceStateTransitionStatus reset in PlaySoloSuccess";

/// See `Render::test_stop`.
fn test_stop(image: &Image) -> Result<[u32; 5]> {
    let stop = image.user(STOPS_TEST)?;
    let text = image.text(TELEPORTS)?;
    let code = image.whole(image.user(TELEPORTS)?)?;
    let takes = (code.iter())
        .skip_while(|i| !i.is_ip_rel_memory_operand() || i.ip_rel_memory_address() as u32 != text)
        .filter(|i| i.code() == Code::Call_rel32_64)
        .take(2);
    let last = takes
        .filter_map(|i| image.whole(i.near_branch_target() as u32).ok())
        .flatten()
        .filter(|i| i.code() == Code::Lea_r64_m && i.is_ip_rel_memory_operand())
        .filter_map(|i| {
            let f = image
                .pe
                .derva::<u64>(i.ip_rel_memory_address() as u32)
                .ok()?;
            // A LEA can also point at code. Its first eight bytes need not be an image pointer.
            let callback = u32::try_from(f.checked_sub(image.base)?).ok()?;
            let calls = image.calls(callback).ok()?;
            <[u32; 1]>::try_from(calls).ok()
        })
        .collect::<Vec<_>>();
    let [[last]] = last[..] else {
        bail!("no unique callback for the end of a test")
    };
    let slots = &image.ro_pointer_slots_many(&[image.user(STARTED)?])[0];
    ensure!(
        slots.len() == 1,
        "{} slots have the end of a start",
        slots.len()
    );
    let room = |f| anyhow::Ok(u32::from(prologue(image, f)?));
    Ok([stop, room(stop)?, last, room(last)?, slots[0]])
}

const FETCHES: &str = "PlaySoloTeleport-FetchPlace";
const NO_PLACE: &str = "Unable to access the DataModel";

/// See `Render::test_moves`.
fn test_moves(image: &Image) -> Result<[u32; 4]> {
    let fetches = image.user(FETCHES)?;
    let text = image.text(NO_PLACE)?;
    let code = image.whole(fetches)?;
    let called =
        |i: &Instruction| (i.code() == Code::Call_rel32_64).then(|| i.near_branch_target() as u32);
    let stays = (code.iter())
        .skip_while(|i| !i.is_ip_rel_memory_operand() || i.ip_rel_memory_address() as u32 != text)
        .find_map(called)
        .with_context(|| format!("{fetches:#x} tells nobody that it has no place"))?;
    let mut moves: Vec<u32> = code.iter().filter_map(called).collect();
    moves.sort_unstable();
    moves.dedup();
    moves.retain(|&f| {
        let code = image.whole(f).unwrap_or_default();
        code.iter().any(|i| called(i) == Some(stays))
    });
    let [moves] = moves[..] else {
        bail!("{} functions take a test to another place", moves.len());
    };
    let room = |f| anyhow::Ok(u32::from(prologue(image, f)?));
    Ok([moves, room(moves)?, stays, room(stays)?])
}

/// See `Render::test_over`.
fn test_over(image: &Image) -> Result<[u32; 2]> {
    let slot = image.class(".?AVPlayTestExecutor@Studio@RBX@@")? + 6 * 8;
    let over = (*image.pe.derva::<u64>(slot)? - image.base) as u32;
    let code = image.whole(over)?;
    let failed = (code.iter())
        .find(|i| i.code() == Code::Cmp_rm8_imm8 && i.op0_kind() == OpKind::Memory)
        .with_context(|| format!("{over:#x} does not ask whether the start failed"))?;
    Ok([slot, failed.memory_displacement32()])
}

const NO_CHILD: &str =
    "[FLog::StudioTestService] Received context change with no child process remaining";

/// See `Render::test_messages`.
fn test_messages(image: &Image) -> Result<[u32; 4]> {
    let test = image.class(".?AVServerAndClientsTestExecutor@Studio@RBX@@")?;
    let slot = |taker| {
        let slots = &image.ro_pointer_slots_many(&[taker])[0];
        let [slot] = slots[..] else {
            bail!("{} slots have {taker:#x}", slots.len());
        };
        Ok(slot)
    };
    let caller = |text| {
        let callers = image.callers(image.user(text)?)?;
        let [taker] = callers[..] else {
            bail!("{} functions call the user of {text:?}", callers.len());
        };
        slot(taker)
    };
    Ok([
        test,
        caller("[FLog::StudioTestService] Arg replied as {}")?,
        caller("[FLog::StudioTestService] EndTestReceived, msg is {}")?,
        slot(image.user(NO_CHILD)?)?,
    ])
}

/// See `Render::new_document`. Nothing but the class's table names its destructor.
fn new_document(image: &Image) -> Result<[u32; 2]> {
    let class = image.class(".?AVScriptDocument@ScriptEditor@RBX@@")?;
    let mut makers = Vec::new();
    for user in image.users_of(class)? {
        makers.extend(image.callers(user)?);
    }
    makers.sort_unstable();
    makers.dedup();
    let [maker] = makers[..] else {
        bail!("{} functions make a document", makers.len());
    };
    Ok([maker, prologue(image, maker)?.into()])
}

const MODE_CHANGED: &str =
    "ModelStreamingMode cannot be changed from a LocalScript. Model behavior will be undefined.";

/// See `Render::noted_models`. The step has a function for each list, which loads the list's address.
/// Of the functions that move their manager on to a list, only the two in question are called side by
/// side, by which list the world uses.
fn noted_models(image: &Image) -> Result<[u32; 5]> {
    let slots = image.class(".?AVInstanceObjectManager@Network@RBX@@")? + 7 * 8;
    let step = (*image.pe.derva::<u64>(slots + 8)? - image.base) as u32;
    // Past the `int3` after what never returns, of which the user of the text has several.
    let calls = |f: u32| {
        anyhow::Ok(
            (image.whole(f)?.iter())
                .filter(|i| i.code() == Code::Call_rel32_64)
                .map(|i| i.near_branch_target() as u32)
                .collect::<Vec<_>>(),
        )
    };
    let mut lists = Vec::new();
    for goes in calls(step)? {
        for i in image.whole(goes)? {
            if i.code() == Code::Lea_r64_m && i.memory_displacement32() > 0x1000 {
                lists.push(u64::from(i.memory_displacement32()));
            }
        }
    }
    // The list that the function moves its first argument on to.
    let list = |f: u32| {
        let code = image.whole(f).ok()?;
        (code.iter())
            .filter(|i| i.code() == Code::Add_rm64_imm32 && i.op0_kind() == OpKind::Register)
            .map(|i| i.immediate(1))
            .find(|to| lists.contains(to))
    };
    let mut found = Vec::new();
    let mut called = calls(image.user(MODE_CHANGED)?)?;
    called.sort_unstable();
    called.dedup();
    let older: Vec<u32> = called.into_iter().filter(|f| list(*f).is_some()).collect();
    let [older] = older[..] else {
        bail!("a changed mode is noted by {older:x?}");
    };
    for caller in image.callers(older)? {
        found.extend(
            calls(caller)?
                .into_iter()
                .filter(|f| *f != older && list(*f).is_some()),
        );
    }
    found.sort_unstable();
    found.dedup();
    let [newer] = found[..] else {
        bail!("beside {older:#x}, models are noted by {found:x?}");
    };
    ensure!(list(older) != list(newer), "both note in one list");
    let [first, second] = [older, newer].map(|f| prologue(image, f));
    Ok([slots, older, first?.into(), newer, second?.into()])
}

fn timed_job(image: &Image, job: &str) -> Result<(u32, u32)> {
    let slot = image.class(job)? + 8 * 8;
    let step = (*image.pe.derva::<u64>(slot)? - image.base) as u32;
    ensure!(
        (image.whole(step)?.iter()).any(|i| i.code() == Code::Movsd_xmm_xmmm64
            && i.op1_kind() == OpKind::Memory
            && i.memory_displacement64() == 8),
        "the step {step:#x} takes no time"
    );
    Ok((slot, step))
}

fn job_steps(image: &Image) -> Result<[u32; 3]> {
    let mut slots = [0; 3];
    let jobs = [
        ".?AVHeartbeatTask@RBX@@",
        ".?AVPreRenderJob@@",
        ".?AVRenderJob@SurfaceController@@",
    ];
    for (slot, job) in slots.iter_mut().zip(jobs) {
        *slot = timed_job(image, job)?.0;
    }
    Ok(slots)
}

/// The slot of `step(world, seconds: f32, parts: shared_ptr, all: bool)` of a `WorldModel`, and the
/// function that finds an object's DataModel, which it asks only after the step.
fn world_step(image: &Image) -> Result<[u32; 2]> {
    let text = "WorldModel stepped outside of DataModel.";
    let users = image.users(text)?;
    let table = image.class(".?AVWorldModel@RBX@@")?;
    let method = |slot| anyhow::Ok(image.pe.derva::<u64>(slot)?.wrapping_sub(image.base) as u32);
    let (slot, step) = (table..table + 0x800)
        .step_by(8)
        .map_while(|slot| Some((slot, method(slot).ok()?)))
        .find(|(_, step)| users.contains(step))
        .context("WorldModel has no such virtual function")?;
    let (text, code) = (u64::from(image.text(text)?), image.whole(step)?);
    let without = (code.iter())
        .position(|i| i.is_ip_rel_memory_operand() && i.ip_rel_memory_address() == text)
        .context("the text is not loaded")?;
    let model = (code.windows(3))
        .filter(|c| c[0].is_call_near() && c[2].code() == Code::Je_rel32_64)
        .find(|c| (code[..without].iter().rev().take(4)).any(|i| i.ip() == c[2].near_branch64()))
        .context("nothing leads to the text")?[0]
        .near_branch64();
    Ok([slot, model as u32])
}

/// See `Render::beat`.
fn beat(image: &Image) -> Result<[u32; 5]> {
    let step = |job: &str| {
        let slot = image.class(job)? + 8 * 8;
        anyhow::Ok((*image.pe.derva::<u64>(slot)? - image.base) as u32)
    };
    let raises = image.users("PreRender")?;
    let raise = (image.calls(step(".?AVPreRenderJob@@")?)?.into_iter())
        .find(|f| raises.contains(f))
        .context("the step of PreRenderJob raises nothing")?;
    // With and without a camera, and with one that waits for the mouse.
    let calls = image.calls(raise)?;
    let input = (calls.iter().copied())
        .find(|f| calls.iter().filter(|call| *call == f).count() == 3)
        .context("no input before PreRender")?;
    let model = job_model(image, step(".?AVHeartbeatTask@RBX@@")?)?;
    let [of_raise, of_input] = [prologue(image, raise)?, prologue(image, input)?].map(u32::from);
    Ok([raise, of_raise, input, of_input, model])
}

/// A waypoint of the engine's own telemetry writes its name into the profiler as kinds 0x1D and
/// 0x1E, through a function that only passes the arguments on to `label`:
/// `mov rax, [state]; cmp dword [rax+running], 0; jne; cmp qword [rax+groups], 0`.
fn profiler(image: &Image) -> Result<Profiler> {
    let waypoint = "[FLog::WaypointTelemetry] {} (waypoint #{}, session #{}): {} ms since last waypoint, {} ms since start";
    let code = image.whole(image.user(waypoint)?)?;
    let pass = code
        .windows(2)
        .find(|w| w[0].code() == Code::Mov_r8_imm8 && w[0].immediate8() == 0x1d)
        .context("a waypoint writes no label")?;
    let label = image.nth_call(pass[1].near_branch_target() as u32, 0)?;
    let code = image.whole(label)?;
    let check = code
        .windows(4)
        .find(|w| {
            w[0].code() == Code::Mov_r64_rm64
                && w[0].is_ip_rel_memory_operand()
                && w[1].code() == Code::Cmp_rm32_imm8
                && w[2].mnemonic() == Mnemonic::Jne
                && w[3].code() == Code::Cmp_rm64_imm8
        })
        .context("a label asks for no group")?;
    Ok(Profiler {
        idle: profiler_idle(image).ok(),
        label,
        label_prologue: prologue(image, label)?,
        state: check[0].ip_rel_memory_address() as u32,
        groups: check[3].memory_displacement32(),
    })
}

/// The profiler asks for automatic buffers on connection. Disconnect ends
/// with a request for idle buffers, serviced by the next frame under the same lock.
fn profiler_idle(image: &Image) -> Result<[u32; 7]> {
    let known = |name| image.known(name)?.unmoved();
    let (automatic, idle) = (known("profiler.automatic")?, known("profiler.idle")?);
    // The check at the end of a frame spans several unwind ranges.
    known("profiler.resize")?;
    // Only the global client pointer comes from disconnect. The rest of
    // this handler also has unrelated masks that change between builds.
    let client = image.known("profiler.disconnect")?.same_on(&[0x8c])?;
    let client = image.one(client.line(0x8c)?)?;
    ensure!(
        client.is_ip_rel_memory_operand() && client.memory_size().size() == 8,
        "different profiler client"
    );
    Ok([
        image.refers(idle, 0x6)?,
        image.refers(idle, 0x11)?,
        image.refers(idle, 0x8e)?,
        image.refers(idle, 0x16)?,
        image.refers(automatic, 0x62)?,
        idle.at,
        client.ip_rel_memory_address() as u32,
    ])
}

/// The theme manager asks for a notice when it applies a theme. Its constructor, which also connects
/// signals, takes the notice's answer.
fn theme(image: &Image) -> Result<[u32; 2]> {
    let connect = image.import_slot(
        "Qt5Core.dll",
        "?connectImpl@QObject@@CA?AVConnection@QMetaObject@@PEBV1@PEAPEAX01PEAVQSlotObjectBase@QtPrivate@@W4ConnectionType@Qt@@PEBHPEBU3@@Z",
    )?;
    let mut found = Vec::new();
    for f in image.users("RequestThemeChange")? {
        let connects = image.whole(f)?.iter().any(|i| {
            i.is_ip_rel_memory_operand() && i.ip_rel_memory_address() == u64::from(connect)
        });
        if !connects {
            found.push(f);
        }
    }
    let [apply] = found[..] else {
        bail!("{} functions apply a theme", found.len());
    };
    Ok([apply, prologue(image, apply)?.into()])
}

/// The root of the Diagnostics tree is built by one caller. Child rows are built from both
/// the initial walk and the notification of a new child. Keep the lookup of Stats itself.
fn diagnostics_view(image: &Image) -> Result<u32> {
    let item = image.class(".?AV?$_Ref_count_obj2@UItemData@RobloxDiagnosticsView@@@std@@")?;
    let makers = image.scan(&image.users_of(item)?, Mnemonic::Call)?.concat();
    let mut found = None;
    for make in makers {
        let [root] = image.callers(make)?[..] else {
            continue;
        };
        let code = image.whole(root)?;
        for w in code.windows(5) {
            if w[0].is_call_near()
                && w[1].mnemonic() == Mnemonic::Mov
                && w[1].op1_register() == Register::RAX
                && w[2].mnemonic() == Mnemonic::Test
                && w[2].op0_register() == Register::RAX
                && w[2].op1_register() == Register::RAX
                && w[3].code() == Code::Je_rel8_64
                && w[4].memory_base() == Register::RAX
                && w[4].memory_displacement32() == 0x10
            {
                ensure!(
                    found.replace(w[3].ip32()).is_none(),
                    "multiple Stats lookups"
                );
            }
        }
    }
    found.context("no Stats lookup in the Diagnostics view")
}

/// Before offering Continue, the Lighting migration checks a task's error, then whether
/// it has a value, then that value. An error and a false answer go to the same return.
fn lighting_result(image: &Image) -> Result<[u32; 2]> {
    let invalid = image.text("Result: Invalid value access")?;
    let mut found = None;
    for f in image.users("Studio.Common.Action.Continue")? {
        let code = image.whole(f)?;
        for w in code.windows(6) {
            if [0, 2, 4].into_iter().all(|i| {
                w[i].code() == Code::Cmp_rm8_imm8
                    && w[i].memory_base() == Register::RBP
                    && w[i].immediate8() == 0
            }) && w[1].mnemonic() == Mnemonic::Jne
                && w[3].code() == Code::Je_rel32_64
                && w[5].mnemonic() == Mnemonic::Je
                && w[1].near_branch_target() == w[5].near_branch_target()
                && w[5].near_branch_target() > w[5].ip()
                && code.iter().any(|i| {
                    i.ip() == w[3].near_branch_target()
                        && i.is_ip_rel_memory_operand()
                        && i.ip_rel_memory_address() == u64::from(invalid)
                })
            {
                let next = w[3].next_ip32();
                let skip = w[5].near_branch_target() as u32 - next;
                ensure!(
                    found.replace([next - 4, skip]).is_none(),
                    "two Lighting tasks"
                );
            }
        }
    }
    found.context("no Lighting result check")
}

/// The border's style sheet names the 3D view's frame and one of its colors.
fn view_border(image: &Image) -> Result<u32> {
    let frames = image.users("WrapperScrollArea")?;
    let mut found = image.users("ViewPortBackground")?;
    found.retain(|f| frames.contains(f));
    let [paint] = found[..] else {
        bail!("{} functions paint the border of the 3D view", found.len());
    };
    Ok(paint)
}

/// Several functions put values on a script's stack and complain with the same text. The one that
/// takes a list of arguments is what a callback that may yield gets its own from.
fn push_arguments(image: &Image) -> Result<[u32; 2]> {
    let push = image.users("Cannot create enough space in lua stack for bridging value")?;
    let calls = image.calls(image.user(
        "Script that implemented this callback has been destroyed while calling async callback",
    )?)?;
    let mut found: Vec<u32> = calls.into_iter().filter(|f| push.contains(f)).collect();
    found.sort_unstable();
    found.dedup();
    let [push] = found[..] else {
        bail!("{} functions give a callback its arguments", found.len());
    };
    // It compares the list's end with its start before anything else.
    let code = image.whole(push)?;
    let mut reads = (code.iter()).filter(|i| i.memory_base() == Register::RCX);
    ensure!(
        reads.next().map(|i| i.memory_displacement64()) == Some(8)
            && reads.next().is_some_and(|i| {
                i.mnemonic() == Mnemonic::Cmp && i.memory_displacement64() == 0
            }),
        "{push:#x} takes no list"
    );
    Ok([push, prologue(image, push)?.into()])
}

/// `PatchBundlerFileWatch` swaps the byte for whether it watches before it says that it starts.
fn file_watch(image: &Image) -> Result<[u32; 2]> {
    let slot = image.class(".?AVPatchBundlerFileWatch@RBX@@")? + 44 * 8;
    let method = (*image.pe.derva::<u64>(slot)? - image.base) as u32;
    ensure!(
        method
            == image.user("[FLog::PatchBundlerFileWatch] PatchBundlerFileWatch watch started")?,
        "{slot:#x} starts no watch"
    );
    let watches = (image.whole(method)?.iter())
        .find(|i| i.code() == Code::Xchg_rm8_r8)
        .context("it does not remember that it watches")?
        .memory_displacement32();
    Ok([slot, watches])
}

/// The build of `IncrementalPatchBuilder` returns at once while another one runs. What starts the
/// builder says so right before the first build.
fn patch_build(image: &Image) -> Result<[u32; 3]> {
    let swaps =
        |i: &Instruction| (i.code() == Code::Xchg_rm8_r8).then(|| i.memory_displacement32());
    let mut found = Vec::new();
    for copy in image.users("IncrementalPatchBuilder: Cannot copy 'from' null instance")? {
        for f in image.callers(copy)? {
            let code = image.whole(f)?;
            let first = (code.iter()).find(|i| i.memory_base() == Register::RCX);
            if first.is_some_and(|r| {
                r.code() == Code::Movzx_r32_rm8
                    && (code.iter()).any(|i| swaps(i) == Some(r.memory_displacement32()))
            }) {
                found.push(f);
            }
        }
    }
    found.dedup();
    let [build] = found[..] else {
        bail!("{} functions build a patch", found.len());
    };
    let mut starts = Vec::new();
    for f in image.callers(build)? {
        let code = image.whole(f)?;
        let before = (code.iter())
            .take_while(|i| !(i.is_call_near() && i.near_branch_target() as u32 == build));
        starts.extend(before.filter_map(swaps).last());
    }
    let [started] = starts[..] else {
        bail!("{} functions start the builder", starts.len());
    };
    Ok([build, prologue(image, build)?.into(), started])
}

/// `IKMoveTo` ends its move and then destroys it, which ends it first if it still goes on. The end
/// reads the first of the parts at once.
fn move_end(image: &Image) -> Result<[u32; 3]> {
    let mut found = Vec::new();
    for f in image.users("Part must be a Part.")? {
        for w in image.calls(f)?.windows(2) {
            if image.calls(w[1]).is_ok_and(|c| c.first() == Some(&w[0])) {
                found.push(w[0]);
            }
        }
    }
    let [end] = found[..] else {
        bail!("{} functions end a move", found.len());
    };
    let code = image.whole(end)?;
    let at = code
        .iter()
        .position(|i| i.code() == Code::Mov_r64_rm64 && i.memory_base() == Register::RCX)
        .context("the end looks at no part")?;
    ensure!(
        code[at..].iter().take(3).any(|i| {
            i.code() == Code::Mov_r64_rm64
                && i.memory_base() == code[at].op0_register()
                && i.memory_displacement64() == 0
        }),
        "{end:#x} does not read the first part"
    );
    let parts = code[at].memory_displacement32();
    Ok([end, prologue(image, end)?.into(), parts])
}

/// `Luau::compile` and its prologue: `loadstring` hands the text to the loader, which calls it first
/// after it has changed how the processor rounds.
fn compiler(image: &Image, loadstring: u32) -> Result<(u32, u8)> {
    let call = |i: &Instruction| {
        (i.mnemonic() == Mnemonic::Call && i.op0_kind() == OpKind::NearBranch64)
            .then(|| i.near_branch_target() as u32)
    };
    let mut loaders: Vec<_> = image.whole(loadstring)?.iter().filter_map(call).collect();
    loaders.sort_unstable();
    loaders.dedup();
    let mut found: Vec<_> = (loaders.into_iter())
        .filter_map(|f| {
            let code = image.whole(f).ok()?;
            let at = code
                .iter()
                .position(|i| i.mnemonic() == Mnemonic::Ldmxcsr)?;
            code[at..].iter().find_map(call)
        })
        .collect();
    found.dedup();
    let [compile] = found[..] else {
        bail!("loadstring compiles with one of {found:x?}");
    };
    Ok((compile, prologue(image, compile)?))
}

/// `owner; known(CreatorType, c_str(join["CreatorTypeEnum"]), &owner)` where a player joins.
fn join_enum(image: &Image) -> Result<u32> {
    let name = "CreatorTypeEnum";
    let text = image.text(name)?;
    let mut found = Vec::new();
    for f in image.users(name)? {
        let code = image.whole(f)?;
        let from = code
            .iter()
            .position(|i| {
                i.is_ip_rel_memory_operand() && i.ip_rel_memory_address() == u64::from(text)
            })
            .context("a reader without the text")?;
        found.extend(code[from..].windows(4).take(20).find_map(|w| {
            let stub = w[3].near_branch_target() as u32;
            (w[0].mnemonic() == Mnemonic::Lea
                && w[0].op0_register() == Register::R8
                && w[0].memory_base() == Register::RSP
                && w[1].op0_register() == Register::RDX
                && w[1].op1_register() == Register::RAX
                && w[3].is_call_near()
                && image
                    .pe
                    .derva_slice::<u8>(stub, 14)
                    .is_ok_and(|b| b[0] == 0xe9 && b[5..] == [0xcc; 9]))
            .then_some(stub)
        }));
    }
    let [stub] = found[..] else {
        bail!("{} functions take the owner's text", found.len());
    };
    Ok(stub)
}

/// What makes Studio's camera service takes the step's function, below which it is asked which of
/// the arrows (0x111 to 0x114) and of W A S D Q E are held. The input service, which moves the camera
/// too, asks the same function. It leaves at once when it shall not look.
fn camera_keys(image: &Image) -> Result<[u32; 2]> {
    let made = image.users_of(image.class(".?AVStudioCameraServiceFactory@RBX@@")?)?;
    let functions = |f: u32, what: Mnemonic| -> Vec<u32> {
        let code = image.whole(f).unwrap_or_default();
        let names = code.iter().filter(|i| i.mnemonic() == what);
        names
            .filter_map(|i| match what {
                Mnemonic::Lea => i
                    .is_ip_rel_memory_operand()
                    .then(|| i.ip_rel_memory_address() as u32),
                _ => (i.op0_kind() == OpKind::NearBranch64).then(|| i.near_branch_target() as u32),
            })
            .collect()
    };
    let asks = |f: &u32| {
        let code = image.whole(*f).unwrap_or_default();
        [0x111, 0x112, 0x113, 0x114, u32::from(b'w')]
            .iter()
            .all(|&key| {
                code.iter().any(|i| {
                    i.mnemonic() == Mnemonic::Mov
                        && i.op0_register() == Register::EDX
                        && i.op1_kind() == OpKind::Immediate32
                        && i.immediate32() == key
                })
            })
    };
    let mut found: Vec<u32> = (made.iter())
        .flat_map(|&f| functions(f, Mnemonic::Lea))
        .flat_map(|f| functions(f, Mnemonic::Call))
        .flat_map(|f| functions(f, Mnemonic::Call))
        .flat_map(|f| functions(f, Mnemonic::Call))
        .filter(asks)
        .collect();
    found.sort_unstable();
    found.dedup();
    let [keys] = found[..] else {
        bail!("{} functions ask for the camera's keys", found.len());
    };
    let look = (image.whole(keys)?.iter())
        .find(|i| i.flow_control() == FlowControl::ConditionalBranch)
        .context("it always looks")?
        .next_ip() as u32;
    Ok([look, prologue(image, look)?.into()])
}

/// See `Render::touch_clock`. What tells of a gesture names itself in the log. A tap's asks the
/// clock how long ago the finger came down, which its one caller has noted, as the long press's
/// two do. A pan's gives a finger's way to what notes it with the time, for the speed.
fn touch_clock(image: &Image) -> Result<[u32; 7]> {
    let log = |text: &str| format!("[DFLog::TouchInputServiceGesture] {text}");
    let tap = image.user(&log(
        "Tap Gesture detected with {} touches. First touch position: ({}, {})",
    ))?;
    let long = image.users(&log("Long Press Gesture - Location: ({}, {}), State: {}"))?;
    let pan = image.user(&log(
        "Pan Gesture - Translation: ({}, {}), Velocity: ({}, {}), State: {}",
    ))?;
    let clock = (image.whole(tap)?.windows(3))
        .find(|w| {
            w[0].code() == Code::Call_rel32_64
                && w[1].mnemonic() == Mnemonic::Movsd
                && w[1].memory_base() == Register::RAX
                && w[2].mnemonic() == Mnemonic::Subsd
        })
        .context("a tap may take any time")?[0]
        .near_branch_target();
    let mut of = [image.callers(tap)?, vec![tap], long, image.calls(pan)?].concat();
    of.sort_unstable();
    of.dedup();
    let mut calls = Vec::new();
    for f in of {
        let code = image.whole(f)?;
        let reads = (code.iter())
            .filter(|i| i.code() == Code::Call_rel32_64 && i.near_branch_target() == clock);
        calls.extend(reads.map(|i| i.ip() as u32));
    }
    let found = calls.len();
    (calls.try_into()).map_err(|_| anyhow::anyhow!("the clock is read {found} times"))
}

/// A flag registers itself with its name, the name's length and the address of its value.
fn flag(image: &Image, name: &str) -> Result<u32> {
    let slots = image.ro_pointer_slots_many(&[image.text(name)?]).remove(0);
    for slot in slots {
        let entry = image.pe.derva_slice::<u64>(slot, 3)?;
        if entry[1] == name.len() as u64 {
            return Ok(entry[2].wrapping_sub(image.base) as u32);
        }
    }
    bail!("no flag registers itself as {name}")
}

/// The class of the handles on what reports counters.
const REPORTER: &str = ".?AUSubsystemHandleImplForT@?1???$startup@V?$SubsystemDefaultFactory@VIRobloxTelemetryImpl@Telemetry@RBX@@@RBX@@@?$Subsystem@VIRobloxTelemetryImpl@Telemetry@RBX@@$00@RBX@@SA?AV?$SubsystemHandle@VIRobloxTelemetryImpl@Telemetry@RBX@@@2@XZ@";

/// The first HTTP request can race Studio changing its initial User-Agent.
/// Find the request constructor and the setter of that same global string.
fn user_agent(image: &Image) -> Result<[u32; 4]> {
    let headers = image.users("User-Agent")?;
    let mut requests = image.users_of(image.class(".?AVHttpRequest@RBX@@")?)?;
    requests.retain(|f| headers.contains(f));
    let [request] = requests[..] else {
        bail!("no unique HTTP request constructor")
    };
    let initial = image.user("Roblox/WinInet")?;
    let agent = image
        .whole(initial)?
        .into_iter()
        .find(|i| {
            i.mnemonic() == Mnemonic::Lea
                && i.op0_register() == Register::RCX
                && i.is_ip_rel_memory_operand()
        })
        .context("no initial User-Agent")?
        .ip_rel_memory_address();
    let assign = image.nth_call(initial, 0)?;
    let start = image.user("%s RobloxApp/%s (%s; RobloxDirectDownload)")?;
    for call in image.whole(start)?.iter().filter(|i| i.is_call_near()) {
        let set = call.near_branch_target() as u32;
        let code = image.whole(set)?;
        if !code.first().is_some_and(|i| {
            i.mnemonic() == Mnemonic::Lea
                && i.is_ip_rel_memory_operand()
                && i.ip_rel_memory_address() == agent
        }) || image.tail_jump(set).ok() != Some(assign)
        {
            continue;
        }
        let sites = |f| -> Result<_> {
            let mut sites = Vec::new();
            for caller in image.callers(f)? {
                for i in image.whole(caller)? {
                    if i.is_call_near() && i.near_branch_target() as u32 == f {
                        sites.push(i.ip32());
                    }
                }
            }
            let [a, b] = sites[..] else {
                bail!("expected two calls to {f:#x}")
            };
            Ok([a, b])
        };
        let [a, b] = sites(request)?;
        let [c, d] = sites(set)?;
        return Ok([a, b, c, d]);
    }
    bail!("no setter for the initial User-Agent")
}

/// See `Render::start_counters`. Who lets go of the reporter calls the third function of its handle. That one
/// calls what reads the flag.
fn start_counters(image: &Image) -> Result<[u32; 2]> {
    let wait = flag(image, "InfluxPointReporterShutdownTimeoutMs")?;
    let handle = image.class(REPORTER)?;
    let let_go = (*image.pe.derva::<u64>(handle + 16)? - image.base) as u32;
    let waits = |f| {
        Ok::<bool, anyhow::Error>((image.whole(f)?.iter()).any(|i| {
            i.mnemonic() == Mnemonic::Movsxd
                && i.is_ip_rel_memory_operand()
                && i.ip_rel_memory_address() == u64::from(wait)
        }))
    };
    for i in image.whole(let_go)? {
        if i.code() == Code::Call_rel32_64 && waits(i.near_branch_target() as u32)? {
            return Ok([i.ip() as u32, wait]);
        }
    }
    bail!("the end of the reporter does not read the flag")
}

/// See `Render::counters_answered`.
fn counters_answered(image: &Image) -> Result<[u32; 2]> {
    let f = image.user("[FLog::TelemetryBatchManager] BatchManager::httpCallback called with err: {} ({}), status code: {}")?;
    let code = image.whole(f)?;
    Ok([f, code.last().context("no code")?.next_ip32()])
}

/// See `Render::shapes`. The conversion and the walk have a text each. The conversion's only caller
/// first reads what the bytes say. Of its own callers, the one for a mesh with a shape gets the
/// shape and the bytes, reads the same and asks for the weight.
fn shapes(image: &Image) -> Result<[u32; 10]> {
    let convert =
        image.user("Data passed to migrateLegacyConvexDecompDataToV8 is already V8 or later")?;
    let walk = image.user("newlyMigratedCount")?;
    let [each] = (image.calls(walk)?.into_iter())
        .filter(|&f| image.calls(f).is_ok_and(|calls| calls.contains(&f)))
        .collect::<Vec<_>>()[..]
    else {
        bail!("the walk through the meshes is not one function that calls itself")
    };
    let [one] = image.callers(convert)?[..] else {
        bail!("the conversion has not one caller")
    };
    let header = image.nth_call(one, 0)?;
    let read = (image.callers(one)?.into_iter())
        .find(|&f| image.nth_call(f, 2).is_ok_and(|third| third == header))
        .context("nothing reads a mesh's shape and converts it")?;
    let [data, text, weighs] = [0, 1, 3].map(|n| image.nth_call(read, n));
    let code = image.whole(read)?;
    let shape = (code.iter())
        .find(|i| i.mnemonic() == Mnemonic::Add && i.op0_register() == Register::RCX)
        .context("the shape is not in the mesh")?
        .immediate(1) as u32;
    let room = |f| Ok::<u32, anyhow::Error>(prologue(image, f)?.into());
    Ok([
        convert,
        room(convert)?,
        walk,
        room(walk)?,
        each,
        data?,
        text?,
        header,
        weighs?,
        shape,
    ])
}

/// The step `WaitForUserSettingsReady` is registered with a table of two functions, the second of which
/// calls the wait. What takes the answer of the request ends by firing the signal of the user, before it
/// frees its text and checks its stack.
fn settings(image: &Image) -> Result<Settings> {
    let name = "WaitForUserSettingsReady";
    let text = image.text(name)?;
    let table = (image.whole(image.user(name)?)?.iter())
        .filter(|i| i.is_ip_rel_memory_operand() && i.mnemonic() == Mnemonic::Lea)
        .map(|i| i.ip_rel_memory_address() as u32)
        .skip_while(|&at| at != text)
        .nth(1)
        .context("the wait for the settings has no table")?;
    let step = (*image.pe.derva::<u64>(table + 8)? - image.base) as u32;
    let wait = image.nth_call(step, 0)?;
    let code = image.whole(wait)?;
    let ready = code
        .windows(3)
        .find(|w| {
            w[0].code() == Code::Call_rm64
                && w[1].code() == Code::Test_rm8_r8
                && w[1].op0_register() == Register::AL
                && w[1].op1_register() == Register::AL
                && w[2].code() == Code::Je_rel8_64
        })
        .context("the wait has no branch on readiness")?;
    let pending = ready[2].ip() as u32;
    let ready = ready[0].memory_displacement32();
    let methods = image.class(".?AVUserContext@Studio@RBX@@")?;
    let method = |at| anyhow::Ok((*image.pe.derva::<u64>(methods + at)? - image.base) as u32);
    let [_, known, ..] = image.whole(method(ready)?)?[..] else {
        bail!("the context does not say whether it is ready");
    };
    let answer = image.user(
        "[FLog::UserContextController] Fetching user setting info failed with response body, '{}' and HttpErrorCode '{}'",
    )?;
    let calls = image.calls(answer)?;
    let name = "AccountAgeInDays";
    let text = image.text(name)?;
    let readers = image.users(name)?;
    let reader = calls.iter().find(|f| readers.contains(f));
    let age = (image
        .whole(*reader.context("the answer names no age")?)?
        .iter())
    .skip_while(|i| !(i.is_ip_rel_memory_operand() && i.ip_rel_memory_address() as u32 == text))
    .find(|i| i.code() == Code::Mov_rm64_r64 && i.memory_base() == Register::RBX)
    .context("the age is kept nowhere")?
    .memory_displacement32();
    let copy = *(image.calls(method(ready + 8)?)?.first()).context("nothing copies the user")?;
    let takes =
        |i: &Instruction| i.code() == Code::Mov_r32_rm32 && i.memory_displacement32() == age;
    ensure!(image.whole(copy)?.iter().any(takes), "the copy has no age");
    let fire = *calls
        .iter()
        .rev()
        .nth(2)
        .context("the answer fires nothing")?;
    let [answered] = image.calls_of(answer, fire)?[..] else {
        bail!("the answer has no unique signal");
    };
    Ok(Settings {
        pending,
        answered,
        id: *calls.first().context("the answer asks for no user")?,
        age,
        known: known.memory_displacement32(),
        copy,
        copy_prologue: prologue(image, copy)?,
    })
}

/// Bytes of whole position-independent instructions covering a 14-byte detour at `rva`.
fn prologue(image: &Image, rva: u32) -> Result<u8> {
    start(image, rva, 14)
}

/// Bytes of the first instructions at `rva`, at least `room` and position-independent.
fn start(image: &Image, rva: u32, room: usize) -> Result<u8> {
    let mut len = 0;
    for i in image.whole(rva)? {
        ensure!(
            !i.is_ip_rel_memory_operand() && i.flow_control() == FlowControl::Next,
            "{rva:#x} has no room for a detour"
        );
        len += i.len();
        if len >= room {
            break;
        }
    }
    Ok(len as u8)
}

/// See `Headless::shoot`. Of the functions the view calls as it takes a DataModel (`bind`), one finds the
/// service that holds the wishes. Among the few that call it too, only this one looks into the list of
/// `TakeScreenshotCaptureAsync`.
fn shoot(image: &Image, bind: u32) -> Result<u32> {
    let parts = |f: u32| -> Result<Vec<u32>> {
        let code = image.whole(f)?.into_iter();
        let parts = code.filter(|i| {
            i.mnemonic() == Mnemonic::Lea
                && !matches!(i.memory_base(), Register::RSP | Register::RIP)
        });
        Ok(parts.map(|i| i.memory_displacement32()).collect())
    };
    let other = image.user("CaptureScreenshot can only be called on the client")?;
    let waits = image.user("TakeScreenshotCaptureAsync can only be called on the client")?;
    let (other, view) = (parts(other)?, parts(bind)?);
    let mut list = parts(waits)?;
    list.retain(|&part| {
        (0x100..0x4000).contains(&part) && !other.contains(&part) && !view.contains(&part)
    });
    let calls = image.whole(bind)?.into_iter().filter(|i| i.is_call_near());
    let calls: Vec<_> = calls.map(|i| i.near_branch_target() as u32).collect();
    let users = image.scan(&calls, Mnemonic::Call)?;
    let mut found: Vec<_> = (users
        .into_iter()
        .filter(|users| users.len() <= 60)
        .flatten())
    .filter(|&f| f != waits && parts(f).is_ok_and(|p| p.iter().any(|p| list.contains(p))))
    .collect();
    found.sort_unstable();
    found.dedup();
    let [shoot] = found[..] else {
        bail!("{found:x?} look for {list:x?}");
    };
    Ok(shoot)
}

/// GetAssetFetchStatus copies the content id, checks whether it is tracked and takes a lock.
/// Only the completion of PreloadAsync does the same under the lock already taken.
fn preload(image: &Image) -> Result<[u32; 3]> {
    let status = image.lea_into(image.user("GetAssetFetchStatus")?, Register::RCX)?;
    let [copy, tracked, lock, ..] = image.calls(status)?[..] else {
        bail!("no tracking check in GetAssetFetchStatus");
    };
    let mut ends = image.callers(tracked)?;
    ends.retain(|&f| {
        image
            .calls(f)
            .is_ok_and(|c| c.starts_with(&[lock, copy, tracked]))
    });
    let [end] = ends[..] else {
        bail!("no unique asset preload completion: {ends:x?}");
    };
    // PreloadAsync takes the address of the Image type getter for its list of content ids.
    let start = image.lea_into(image.user("PreloadAsync")?, Register::RAX)?;
    let getter = image.lea_into(start, Register::RAX)?;
    let [name, ret] = image.decode(getter)?[..] else {
        bail!("no preload image type getter");
    };
    ensure!(
        name.mnemonic() == Mnemonic::Lea
            && name.is_ip_rel_memory_operand()
            && ret.mnemonic() == Mnemonic::Ret
    );
    Ok([
        end,
        prologue(image, end)?.into(),
        name.ip_rel_memory_address() as u32,
    ])
}

/// See `Headless::pose`. The view, which asks a real headset in each frame, hands on the head, the floor and
/// the hands one after another. The part in edx is a constant or an offset from zero in r9d.
/// What says whether there is one has a bool in r8 instead of a pointer.
fn pose(image: &Image, update: u32) -> Result<u32> {
    let code = image.whole(update)?;
    let part = |part: u64| {
        let mut calls = code.windows(4).filter(|w| {
            w[0].mnemonic() == Mnemonic::Lea
                && w[0].op0_register() == Register::R8
                && w[1].op0_register() == Register::EDX
                && match w[1].code() {
                    Code::Lea_r32_m => {
                        w[1].memory_base() == Register::R9 && w[1].memory_displacement64() == part
                    }
                    Code::Mov_r32_imm32 => u64::from(w[1].immediate32()) == part,
                    _ => false,
                }
                && w[3].is_call_near()
        });
        calls.next().map(|w| w[3].near_branch_target() as u32)
    };
    match [3, 1, 2].map(part) {
        [Some(a), Some(b), Some(c)] if a == b && b == c => Ok(a),
        found => bail!("the view hands on poses in another way: {found:x?}"),
    }
}

/// See `Headless::unworn`. The last thing the view does without a headset: find the service, turn VR off
/// and write its four poses, each three rows of the same bytes.
fn unworn(image: &Image, update: u32) -> Result<[u32; 2]> {
    let code = image.whole(update)?;
    let calls: Vec<_> = code.iter().filter(|i| i.is_call_near()).collect();
    let resets = |i: &&Instruction| {
        let code = image.pieces(i.near_branch_target() as u32);
        code.is_ok_and(|code| {
            let writes = |i: &&Instruction| {
                i.mnemonic() == Mnemonic::Movups && i.memory_base() == Register::RCX
            };
            code.iter().filter(writes).count() == 12
        })
    };
    let last = calls
        .iter()
        .rposition(resets)
        .context("nothing resets the poses")?;
    let [find, _, reset] = calls[..=last].last_chunk().context("no service")?;
    Ok([find, reset].map(|i| i.near_branch_target() as u32))
}

/// See `Headless::drawn_assets`.
fn drawn_assets(image: &Image, skip: u32) -> Result<[[u32; 2]; 2]> {
    let start = image.lea_into(image.user("PreloadAsync")?, Register::RAX)?;
    let asks = |f: u32| {
        let reads = |i: &Instruction| {
            i.is_ip_rel_memory_operand() && i.ip_rel_memory_address() == u64::from(skip)
        };
        image.whole(f).is_ok_and(|code| code.iter().any(reads))
    };
    // Past the `int3` in them, where `Image::calls` ends.
    let called = |f: u32| -> Result<Vec<u32>> {
        let code = image.whole(f)?.into_iter().filter(|i| i.is_call_near());
        Ok(code.map(|i| i.near_branch_target() as u32).collect())
    };
    let mut found = vec![];
    for each in called(start)? {
        found.extend(called(each)?.into_iter().filter(|&f| asks(f)));
    }
    found.sort_unstable();
    found.dedup();
    let [a, b] = found[..] else {
        bail!("{found:x?} ask for the switch");
    };
    Ok([
        [a, prologue(image, a)?.into()],
        [b, prologue(image, b)?.into()],
    ])
}

/// See `Headless::preload_failed`. Studio's own words take a request, with its callback at 0x18 and the
/// content id at 0x20, and the result, with the error at 0x10 and its state at 0x20.
fn preload_failed(image: &Image, end: u32) -> Result<[u32; 3]> {
    let reads = |code: &[Instruction], what, base, at| {
        code.iter().any(|i| {
            i.mnemonic() == what && i.memory_base() == base && i.memory_displacement64() == at
        })
    };
    let tell = image.user("ContentId: {} failed due to: {}")?;
    let code = image.whole(tell)?;
    ensure!(
        reads(&code, Mnemonic::Cmp, Register::RDX, 0x20)
            && reads(&code, Mnemonic::Mov, Register::RDX, 0x10)
            && reads(&code, Mnemonic::Call, Register::RAX, 8)
            && reads(&code, Mnemonic::Lea, Register::RBX, 0x20)
            && reads(&code, Mnemonic::Mov, Register::RBX, 0x18),
        "{tell:#x} reads its request in another way"
    );
    // The plain download first takes itself off the provider's count. Its request has the content id at
    // 0x68 and the getter of the asset's type at 0x90.
    let mut takes = image.callers(end)?;
    takes.retain(|&f| {
        image.whole(f).is_ok_and(|code| {
            code.iter()
                .take(20)
                .any(|i| i.has_lock_prefix() && i.mnemonic() == Mnemonic::Dec)
                && reads(&code, Mnemonic::Call, Register::RCX, 0x90)
                && reads(&code, Mnemonic::Lea, Register::RBX, 0x68)
                && reads(&code, Mnemonic::Mov, Register::RDI, 0x20)
        })
    });
    let [take] = takes[..] else {
        bail!("no unique end of a plain asset download: {takes:x?}");
    };
    Ok([take, prologue(image, take)?.into(), tell])
}

/// The first code address in a property's registration is its getter.
fn getter(image: &Image, registration: u32) -> Result<u32> {
    (image.whole(registration)?.iter())
        .filter(|i| i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand())
        .map(|i| i.ip_rel_memory_address() as u32)
        .find(|&at| image.is_code(at))
        .context("property has no getter")
}

fn scene_count(image: &Image, name: &str) -> Result<[u32; 2]> {
    let get = getter(image, image.user(name)?)?;
    Ok([get, prologue(image, get)?.into()])
}

/// See `Headless::loaded`.
fn loaded(image: &Image) -> Result<(u32, u32, [u32; 2])> {
    let mut classes = image.users("IsLoaded")?;
    let images = image.users("Image")?;
    classes.retain(|f| images.contains(f));
    let last = |f: u32| -> Result<u32> {
        let end = image.whole(f)?.last().copied();
        let end = end.filter(|i| i.mnemonic() == Mnemonic::Jmp);
        Ok(end
            .context("a getter of IsLoaded ends in no other")?
            .near_branch_target() as u32)
    };
    let mut asked = classes.into_iter().map(|class| -> Result<(u32, u32)> {
        let method = last(getter(image, class)?)?;
        let at = (image.whole(method)?.iter())
            .find(|i| i.mnemonic() == Mnemonic::Add && i.op0_register() == Register::RCX)
            .context("an image is at no place in its class")?
            .immediate32();
        Ok((last(method)?, at))
    });
    let (Some(label), Some(button), None) = (asked.next(), asked.next(), asked.next()) else {
        bail!("not two classes have an Image that IsLoaded");
    };
    let ((loaded, label), (button, at)) = (label?, button?);
    ensure!(
        loaded == button,
        "a label asks another question than a button"
    );
    let code = image.whole(loaded)?;
    let texture = (code.iter())
        .find(|i| i.code() == Code::Mov_r64_rm64 && i.memory_base() == Register::RCX)
        .context("an image has no texture")?
        .memory_displacement32();
    ensure!(
        (code.iter()).any(|i| i.is_call_near_indirect() && i.memory_displacement32() == 0x10),
        "a texture is not asked"
    );
    Ok((loaded, texture, [label, at]))
}

/// Several bindings choose between two calls with the same arguments: notifySleeping
/// followed by a jump over notifyAwake.
fn light_sleep(image: &Image) -> Result<(u32, u8, u32, u32)> {
    let awake =
        image.user("[FLog::GfxClustersFull] notifyAwake, adding cluster %p to dynamic nodes")?;
    let mut found = Vec::new();
    for f in image.callers(awake)? {
        let code = image.whole(f)?;
        for (i, call) in code.iter().enumerate() {
            if !call.is_call_near() || call.near_branch_target() != awake as u64 {
                continue;
            }
            // Some callers repeat the same null check on the second argument on both paths.
            let (sleep, jump) = match &code[..i] {
                [.., a, b, sleep, jump, c, d]
                    if a == c
                        && b == d
                        && a.mnemonic() == Mnemonic::Test
                        && b.mnemonic() == Mnemonic::Cmove
                        && b.op0_register() == Register::RDX =>
                {
                    (sleep, jump)
                }
                [.., sleep, jump] => (sleep, jump),
                _ => continue,
            };
            if sleep.is_call_near()
                && jump.is_jmp_short_or_near()
                && jump.near_branch_target() == call.next_ip()
            {
                found.push(sleep.near_branch_target() as u32);
            }
        }
    }
    found.dedup();
    let [sleep] = found[..] else {
        bail!("expected one counterpart of notifyAwake, found {found:x?}");
    };
    let (binding, invalidate) = sleeping_binding(image, "LightObject")?;
    Ok((sleep, prologue(image, sleep)?, binding, invalidate))
}

/// The binding's invalidate method queues a scene update.
fn sleeping_binding(image: &Image, name: &str) -> Result<(u32, u32)> {
    let mut tables = image.vftables(image.text(&format!(".?AV{name}@Graphics@RBX@@"))? - 16)?;
    tables.sort_unstable();
    let [(0, _), (_, binding)] = tables[..] else {
        bail!("unexpected {name} vftables {tables:x?}");
    };
    let queue = image.user("[FLog::GfxClustersFull] Frame %u: Queue invalidate part: %p")?;
    let mut methods = (0..6)
        .filter_map(|slot| image.method(binding, slot).ok())
        .filter(|&f| image.tail_jump(f).ok() == Some(queue));
    let (Some(invalidate), None) = (methods.next(), methods.next()) else {
        bail!("no unique {name} update");
    };
    Ok((binding, invalidate))
}

fn moved(image: &Image) -> Result<Moved> {
    let near_call = |i: &Instruction| {
        (i.mnemonic() == Mnemonic::Call && i.op0_kind() == OpKind::NearBranch64)
            .then(|| i.near_branch_target() as u32)
    };
    let told = image.user("[FLog::GfxClustersFull] BasePart::notifyVisuallyMoved wakes part %p")?;
    let joint = image.user("Inconsistent joint state when adding primitive")?;
    let shown = image.user("[FLog::GfxClustersFull] Part %p already has a binding %p; skipping add - it will hopefully be requeued by instanced cluster")?;
    let callers = image.scan(&[told, joint], Mnemonic::Call)?;
    // Primitive::setCoordinateFrame begins with the place it has:
    // lea node, [rcx + node_of]; ...; mov rcx, node; call place
    let places: Vec<(u32, u32)> = callers[0]
        .iter()
        .filter_map(|&f| {
            let code = image.whole(f).ok()?;
            let at = code.iter().position(|i| near_call(i).is_some())?;
            let lea = code[..at]
                .iter()
                .find(|i| i.code() == Code::Lea_r64_m && i.memory_base() == Register::RCX)?;
            Some((near_call(&code[at])?, lea.memory_displacement32()))
        })
        .collect();
    let [(place, node_of)] = places[..] else {
        bail!("{} functions move a part from its place", places.len());
    };
    // World::insertPrimitive: lock inc [count]; ...; call number(node, count)
    let (insert, count, number) = callers[1]
        .iter()
        .find_map(|&f| {
            let code = image.whole(f).ok()?;
            let at = code
                .iter()
                .position(|i| i.mnemonic() == Mnemonic::Inc && i.has_lock_prefix())?;
            let number = code[at..].iter().find_map(near_call)?;
            Some((f, code[at].ip_rel_memory_address() as u32, number))
        })
        .context("nothing counts the primitives")?;
    let number_of = image
        .whole(number)?
        .iter()
        .find(|i| i.code() == Code::Mov_rm64_r64 && i.memory_base() == Register::RCX)
        .context("a primitive keeps no number")?
        .memory_displacement32();
    // Its caller, given a part, compares workspace->world with part->primitive->world.
    let update = image.callers(insert)?;
    let [update] = update[..] else {
        bail!("{} functions insert primitives", update.len());
    };
    let loads: Vec<u32> = image
        .whole(update)?
        .iter()
        .filter(|i| i.code() == Code::Mov_r64_rm64 && i.op1_kind() == OpKind::Memory)
        .take(3)
        .map(Instruction::memory_displacement32)
        .collect();
    let [workspace_world, primitive_of, world_of] = loads[..] else {
        bail!("{update:#x} compares no worlds");
    };
    let character = image
        .whole(shown)?
        .iter()
        .find(|i| i.code() == Code::Test_rm8_imm8 && i.immediate8() == 2)
        .context("no part belongs to a character")?
        .memory_displacement32();
    Ok(Moved {
        moved: told,
        moved_prologue: prologue(image, told)?,
        place,
        node_of,
        primitive_of,
        world_of,
        workspace_world,
        number_of,
        count,
        character,
    })
}

/// What `effects.rs` in the backend needs. What an emitter has still to emit is counted on it by the
/// receivers of its two signals, which its constructor names; the function that brings it up to date on
/// the side that draws reads that count.
fn effects(image: &Image) -> Result<Effects> {
    let near_call = |i: &Instruction| {
        (i.mnemonic() == Mnemonic::Call && i.op0_kind() == OpKind::NearBranch64)
            .then(|| i.near_branch_target() as u32)
    };
    let asks = |i: &Instruction, size: MemorySize| {
        i.mnemonic() == Mnemonic::Cmp && i.op0_kind() == OpKind::Memory && i.memory_size() == size
    };
    // mov rax,[rcx+receiver]; add [rax+count],edx; ret      mov rax,[rcx+receiver]; mov [rax+count],0; ret
    let slot = |rva: u32| {
        let code = image.pe.derva::<[u8; 15]>(rva).ok()?;
        let [0x48, 0x8b, 0x41, receiver, what @ ..] = *code else {
            return None;
        };
        let count = u32::from_le_bytes(what[2..6].try_into().unwrap());
        match (&what[..2], what[6]) {
            ([0x01, 0x90], 0xc3) => Some((false, receiver.into(), count)),
            ([0xc7, 0x80], 0) => Some((true, receiver.into(), count)),
            _ => None,
        }
    };
    let slots = |f: u32| -> Result<[Option<(u32, u32, u32)>; 2]> {
        let mut found = [None; 2];
        for i in image.whole(f)? {
            if i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand() {
                let rva = i.ip_rel_memory_address() as u32;
                if let Some((clear, receiver, count)) = slot(rva) {
                    found[usize::from(clear)] = Some((rva, receiver, count));
                }
            }
        }
        Ok(found)
    };
    let (emitter_made, (emit, receiver, count), clear) =
        (image.users("ParticleEmitter")?.into_iter())
            .find_map(|f| match slots(f).ok()? {
                [Some(emit), Some(clear)] if emit.2 == clear.2 => Some((f, emit, clear.0)),
                _ => None,
            })
            .context("no emitter counts what it is to emit")?;
    // Its settings are a part of it: lea rcx,[this+settings]; call
    let settings = (image.whole(emitter_made)?.iter())
        .find(|i| {
            i.code() == Code::Lea_r64_m
                && i.op0_register() == Register::RCX
                && !i.is_ip_rel_memory_operand()
        })
        .context("an emitter has no settings")?
        .memory_displacement32();
    let explosions = image.vftables(image.text(".?AVExplosion@RBX@@")? - 16)?;
    let explosions: Vec<_> = explosions.into_iter().map(|v| v.1).collect();
    let explosion_made = (image.referencing(&explosions)?.concat().into_iter())
        .find(|&f| {
            let pressure = |i: &Instruction| {
                i.code() == Code::Mov_rm32_imm32 && i.immediate32() == 500_000f32.to_bits()
            };
            image.whole(f).is_ok_and(|code| code.iter().any(pressure))
        })
        .context("nothing makes an explosion")?;
    // mov rax,[object+of]; cmp [rax+count],0; ...; cmp [object+frames],0; ...; mov edx,[object+frames]; ...;
    // call forward
    let update = |f: u32| -> Option<Effects> {
        let code = image.whole(f).ok()?;
        let at = code
            .iter()
            .position(|i| asks(i, MemorySize::UInt32) && i.memory_displacement32() == count)?;
        let of = code[..at]
            .iter()
            .rfind(|i| i.op0_register() == code[at].memory_base())?;
        let object = of.memory_base();
        let ours = |i: &&Instruction| i.memory_base() == object;
        let frames = code[at + 1..]
            .iter()
            .find(|i| asks(i, MemorySize::UInt32) && ours(i))?
            .memory_displacement32();
        let told = code.iter().position(|i| {
            i.code() == Code::Mov_r32_rm32
                && i.op0_register() == Register::EDX
                && ours(&i)
                && i.memory_displacement32() == frames
        })?;
        // A saved emitter can be the argument to forward. In that case the
        // first LEA on this object is a different field, used by a virtual call.
        let emitter = image
            .value("/render/headless/effects/emitter")
            .ok()
            .filter(|&field| {
                code.iter().any(|i| {
                    i.code() == Code::Mov_r64_rm64 && ours(&i) && i.memory_displacement32() == field
                })
            })
            .or_else(|| {
                code.iter()
                    .find(|i| i.code() == Code::Lea_r64_m && ours(i))
                    .map(Instruction::memory_displacement32)
            })?;
        // movzx eax,[rcx+enabled]; movd xmm1,eax: times the rate
        let enabled = code
            .windows(2)
            .find(|w| w[0].mnemonic() == Mnemonic::Movzx && w[1].mnemonic() == Mnemonic::Movd)?;
        Some(Effects {
            update: [f, 0],
            of: [of.memory_displacement32(), 0],
            emitter,
            frames,
            forward: code[told..].iter().find_map(near_call)?,
            enabled: enabled[0].memory_displacement32(),
            ..Default::default()
        })
    };
    let mut rules = (image.users("Texture")?.into_iter())
        .find_map(update)
        .context("nothing emits what an emitter counted")?;
    let explode = image.user("rbxasset://textures/particles/explosion01_implosion_main.dds")?;
    let code = image.whole(explode)?;
    let of = (code.iter())
        .find(|i| i.code() == Code::Mov_r64_rm64 && i.memory_base() == Register::RCX)
        .context("what draws an explosion does not know it")?;
    let emitters: Vec<u32> = (code.iter())
        .filter(|i| asks(i, MemorySize::UInt64))
        .map(Instruction::memory_displacement32)
        .collect();
    ensure!(!emitters.is_empty(), "an explosion has no emitters");
    // It steps an emitter over and over: the one thing it calls with a time.
    let step = (image.whole(rules.forward)?.iter())
        .skip_while(|i| i.mnemonic() != Mnemonic::Movss)
        .find_map(near_call)
        .context("nothing moves an emitter on")?;
    let code = image.pieces(step)?;
    let speed = (code.iter())
        .find(|i| i.mnemonic() == Mnemonic::Mulss && i.memory_base() == Register::RCX)
        .context("an emitter has no speed")?
        .memory_displacement32();
    // movss xmm0,[emitter+longest]; addss xmm0,[emitter+shortest]
    let life = (code.windows(2))
        .find(|w| {
            let [longest, shortest] =
                [&w[0], &w[1]].map(|i| (i.mnemonic(), i.memory_base(), i.memory_displacement32()));
            longest.0 == Mnemonic::Movss
                && shortest == (Mnemonic::Addss, longest.1, longest.2.wrapping_sub(4))
        })
        .context("a particle lives for no time")?[0]
        .memory_displacement32();
    let setters = image.byte_stores(rules.enabled - settings)?;
    let enable = (setters.into_iter())
        .find(|&f| {
            image.whole(f).is_ok_and(|code| {
                (code.iter()).any(|i| {
                    i.code() == Code::Lea_r64_m
                        && i.memory_base() == Register::RCX
                        && i.memory_displacement64() == (settings as u64).wrapping_neg()
                })
            })
        })
        .context("nothing turns an emitter on")?;
    rules.update[1] = explode;
    rules.of[1] = of.memory_displacement32();
    Ok(Effects {
        made: [emitter_made, explosion_made],
        made_prologue: [
            prologue(image, emitter_made)?,
            prologue(image, explosion_made)?,
        ],
        update_prologue: [prologue(image, rules.update[0])?, prologue(image, explode)?],
        emit,
        clear,
        receiver,
        count,
        settings,
        enable,
        enable_prologue: prologue(image, enable)?,
        step,
        step_prologue: prologue(image, step)?,
        emitters,
        life,
        speed,
        flat: flat(image, rules.forward)?,
        names: names(image)?,
        trails: trails(image)?,
        ..rules
    })
}

fn flat(image: &Image, forward: u32) -> Result<Flat> {
    let memory = |i: &Instruction, code: Code| i.code() == code && !i.is_ip_rel_memory_operand();
    let find = |code: &[Instruction], what: Code| {
        (code
            .iter()
            .find(|i| memory(i, what) && i.memory_base() != Register::None))
        .map(Instruction::memory_displacement32)
    };
    // Its constructor names the receivers. mov rdi,[this+state_of]; ...; add [state+count],n
    let (made, emit, clear) = (image.users("ParticleEmitter2D")?.into_iter())
        .find_map(|f| {
            let receivers: Vec<_> = (image.whole(f).ok()?.iter())
                .filter(|i| i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand())
                .map(|i| i.ip_rel_memory_address() as u32)
                .filter(|&f| image.is_code(f))
                .collect();
            let with = |what| {
                (receivers.iter().copied())
                    .find(|&r| image.whole(r).is_ok_and(|code| find(&code, what).is_some()))
            };
            Some((f, with(Code::Add_rm32_r32)?, with(Code::Mov_rm8_imm8)?))
        })
        .context("no emitter of the interface counts what it is to emit")?;
    let state_of = (image.whole(emit)?.iter())
        .find(|i| memory(i, Code::Mov_r64_rm64) && i.memory_base() == Register::RBX)
        .context("an emitter of the interface has no state")?
        .memory_displacement32();
    // It publishes all parts of its properties one after another.
    let publish = (image.calls(made)?.windows(4))
        .find(|w| w.iter().all(|&f| f == w[0]))
        .context("an emitter of the interface publishes nothing")?[0];
    // cmp [item+clear],0; ...; mov edx,[item+forward]; ...; call forward; ...; cmp [item+emits],0
    let (burst, code) = (image.callers(forward)?.into_iter())
        .find_map(|f| {
            let code = image.whole(f).ok()?;
            let first = code.iter().find(|i| i.mnemonic() == Mnemonic::Cmp)?;
            memory(first, Code::Cmp_rm8_imm8).then_some((f, code))
        })
        .context("nothing emits in the interface")?;
    let forward = find(&code, Code::Mov_r32_rm32).context("no steps to go")?;
    let emits = find(&code, Code::Cmp_rm32_r32).context("nothing to emit")?;
    // Its caller asks for the state and takes the settings over:
    // movzx eax,[item+on]; movd xmm1,eax; cvtdq2ps xmm1,xmm1; mulss xmm1,[item+rate]; ...; call set_rate
    let [part] = image.callers(burst)?[..] else {
        bail!("{burst:#x} has several callers");
    };
    let parts = image.pe.exception()?.image();
    let mut i = parts.partition_point(|f| f.BeginAddress < part);
    while parts[i - 1].EndAddress == parts[i].BeginAddress {
        i -= 1;
    }
    let frame = image.pieces(parts[i].BeginAddress)?;
    let state = find(&frame, Code::Cmp_rm64_imm8).context("no state is drawn")?;
    let (settings, on, rate, set_rate) = (frame.iter())
        .filter(|i| i.code() == Code::Call_rel32_64)
        .map(|i| i.near_branch_target() as u32)
        .find_map(|f| {
            let code = image.whole(f).ok()?;
            let at = code.windows(4).position(|w| {
                w[0].mnemonic() == Mnemonic::Movzx
                    && w[1].mnemonic() == Mnemonic::Movd
                    && w[2].mnemonic() == Mnemonic::Cvtdq2ps
                    && w[3].mnemonic() == Mnemonic::Mulss
            })?;
            let call = code[at..]
                .iter()
                .find(|i| i.code() == Code::Call_rel32_64)?;
            let [on, rate] = [0, 3].map(|n| code[at + n].memory_displacement32());
            Some((f, on, rate, call.near_branch_target() as u32))
        })
        .context("an emitter of the interface has no rate")?;
    // movups xmm0,[state+enabled]; movups [item+on],xmm0
    let enabled = (image.callers(settings)?.into_iter())
        .find_map(|f| {
            let code = image.whole(f).ok()?;
            let w = code.windows(2).find(|w| {
                w[0].code() == Code::Movups_xmm_xmmm128
                    && w[1].code() == Code::Movups_xmmm128_xmm
                    && w[1].memory_displacement32() == on
            })?;
            Some(w[0].memory_displacement32())
        })
        .context("nothing takes over whether an emitter of the interface is on")?;
    let hooks = [made, emit, clear, publish, burst];
    let mut prologues = [0; 5];
    for (length, f) in prologues.iter_mut().zip(hooks) {
        *length = prologue(image, f)?;
    }
    Ok(Flat {
        hooks,
        prologues,
        set_rate,
        state_of,
        enabled,
        state,
        rate,
        forward,
        emits,
    })
}

const PLUGIN_ROUTER: &str = ".?AVPluginConnectionRouter@Studio@RBX@@";

fn plugin_router(image: &Image) -> Result<(u32, u8)> {
    let table = image.class(PLUGIN_ROUTER)?;
    let readers = image.users("edittargetid")?;
    let mut found = image.users_of(table)?;
    found.retain(|f| readers.contains(f));
    let [router] = found[..] else {
        bail!("no unique plugin router reading the Edit target");
    };
    Ok((router, prologue(image, router)?))
}

fn edit_target(image: &Image) -> Result<[u32; 3]> {
    use Register::{RAX, RBX, RCX, RDX};
    let mut found = Vec::new();
    for (part, table) in image.vftables(image.text(PLUGIN_ROUTER)? - 16)? {
        // The plugin endpoints are a secondary interface. Its third method
        // returns an optional PID and string, setting a byte on either path.
        if part == 0 {
            continue;
        }
        let Ok(find) = image.method(table, 3) else {
            continue;
        };
        let code = image.whole(find)?;
        let stores = |kind, at| {
            code.iter().any(|i| {
                i.code() == kind && i.memory_base() == RBX && i.memory_displacement32() == at
            })
        };
        if !stores(Code::Mov_rm32_r32, 0)
            || !stores(Code::Lea_r64_m, 8)
            || !stores(Code::Mov_rm8_imm8, 40)
            || !code
                .iter()
                .any(|i| i.op0_register() == RBX && i.op1_register() == RDX)
        {
            continue;
        }
        for slot in 1..=2 {
            let change = image.whole(image.method(table, slot)?)?;
            ensure!(
                change.iter().any(|i| i.mnemonic() == Mnemonic::Call
                    && i.memory_base() == RAX
                    && i.memory_displacement32() == slot * 8),
                "different plugin endpoint"
            );
        }
        // Unregister destroys the very same value, with its string at +8.
        let drop = image.nth_call(image.method(table, 2)?, 0)?;
        let release = image.whole(drop)?;
        let resets = |at, value| {
            release.iter().any(|i| {
                i.mnemonic() == Mnemonic::Mov
                    && i.memory_base() == RBX
                    && i.memory_displacement32() == at
                    && i.try_immediate(1).ok() == Some(value)
            })
        };
        ensure!(
            release.iter().any(|i| i.code() == Code::Mov_r64_rm64
                && i.memory_base() == RCX
                && i.memory_displacement32() == 32)
                && resets(8, 0)
                && resets(24, 0)
                && resets(32, 15),
            "different endpoint destructor"
        );
        found.push([table + 8, find, drop]);
    }
    let [target] = found[..] else {
        bail!("no unique Edit target lookup")
    };
    Ok(target)
}

fn players(image: &Image) -> Result<Players> {
    let start = image.user(
        "[FLog::PlaceEventHandler] Discarding pending web launch request for a different user",
    )?;
    let code = image.whole(start)?;
    let held = (code.iter())
        .find(|i| i.memory_base() == Register::RCX && i.memory_displacement32() != 0)
        .context("the start asks for nothing")?
        .memory_displacement32();
    // The object made of the options makes a part of itself of those about who started the program.
    let mut made = image.users("parentpid")?;
    for _ in 0..2 {
        made = image.scan(&made, Mnemonic::Call)?.concat();
        made.dedup();
        ensure!(made.len() == 1, "{made:x?} read who started the program");
    }
    let connect = image.user("[FLog::Network] NetworkClient:Create")?;
    let number = image.user("createServerPlayer should only be called from the server side!")?;
    Ok(Players {
        connect,
        connect_prologue: prologue(image, connect)?,
        number,
        number_prologue: prologue(image, number)?,
        start,
        start_prologue: prologue(image, start)?,
        held,
        parse: image.user("-startEvent")?,
        made: made[0],
        router: without("starting the test server early", plugin_router(image)),
        target: without("Edit target for the test server", edit_target(image)).unwrap_or_default(),
        patch: without("player script lookup", player_patch(image)).unwrap_or_default(),
        join_writes: without("sharing the join cache", join_writes(image)).unwrap_or_default(),
    })
}

/// All three writers ask the same function for storage and branch on a null result.
fn join_writes(image: &Image) -> Result<[u32; 3]> {
    let names = [
        "SharedString-writeToPlaceIdTable",
        "SharedString-writeSharedStringToInstanceDataTable",
        "SharedString-writeNetAssetToInstanceDataTable",
    ];
    let mut calls = [0; 3];
    let mut storage = 0;
    for (i, name) in names.into_iter().enumerate() {
        let text = u64::from(image.text(name)?);
        let code = image.whole(image.user(name)?)?;
        let w = code
            .windows(5)
            .find(|w| w[0].is_ip_rel_memory_operand() && w[0].ip_rel_memory_address() == text)
            .context("missing join cache lookup")?;
        ensure!(
            w[0].op0_register() == Register::RCX
                && w[1].code() == Code::Call_rel32_64
                && w[1].len() == 5
                && w[2].mnemonic() == Mnemonic::Mov
                && w[2].op1_register() == Register::RAX
                && w[3].code() == Code::Test_rm64_r64
                && w[3].op0_register() == Register::RAX
                && w[3].op1_register() == Register::RAX
                && w[4].mnemonic() == Mnemonic::Je
        );
        ensure!(i == 0 || w[1].near_branch_target() == storage);
        storage = w[1].near_branch_target();
        calls[i] = w[1].ip() as u32;
    }
    Ok(calls)
}

/// When counting starts Studio looks up its patch with (out, kind, true), then calls slot 1
/// of the returned shared_ptr. A player can ask for the same object without creating one.
fn player_patch(image: &Image) -> Result<[u32; 3]> {
    let code = image.whole(image.user("StartNumAfterUpdate")?)?;
    let mut calls = code.windows(9).filter(|w| {
        w[0].code() == Code::Mov_r8_imm8
            && w[0].op0_register() == Register::R8L
            && w[0].immediate8() == 1
            && w[1].code() == Code::Mov_r32_imm32
            && w[1].op0_register() == Register::EDX
            && w[2].code() == Code::Lea_r64_m
            && w[2].op0_register() == Register::RCX
            && w[3].code() == Code::Call_rel32_64
            && w[5].code() == Code::Mov_r64_rm64
            && w[5].memory_base() == w[2].memory_base()
            && w[5].memory_displacement64() == w[2].memory_displacement64()
            && w[8].code() == Code::Call_rm64
            && w[8].memory_base() == Register::RAX
            && w[8].memory_displacement64() == 8
    });
    let w = calls.next().context("missing patch lookup")?;
    ensure!(calls.next().is_none(), "ambiguous patch lookup");
    Ok([
        w[3].near_branch_target() as u32,
        w[1].immediate32(),
        image.class(".?AVDataModelPatchConfigurer@RBX@@")?,
    ])
}

fn names(image: &Image) -> Result<Names> {
    // mov rax,[figure+..]; ...; mov [rax+name],rbp; mov [rax+name+8],rbp; ...; the same for its health
    let forgets = |f: u32| {
        image.pieces(f).is_ok_and(|code| {
            let kept: Vec<_> = (code.iter())
                .filter(|i| {
                    i.code() == Code::Mov_rm64_r64
                        && !matches!(i.memory_base(), Register::None | Register::RSP)
                })
                .map(Instruction::memory_displacement32)
                .collect();
            let calls = (code.iter()).any(|i| i.code() == Code::Call_rel32_64);
            !calls && matches!(kept[..], [a, b, c, d] if b == a + 8 && c > b && d == c + 8)
        })
    };
    for (of, table) in image.vftables(image.text(".?AVHumanoid@RBX@@")? - 16)? {
        let methods = (table..).step_by(8).map_while(|slot| {
            let f = image.pe.derva::<u64>(slot).ok()?.checked_sub(image.base)? as u32;
            image.is_code(f).then_some((slot, f))
        });
        for (draw, f) in methods.filter(|_| of != 0) {
            for helper in image.calls(f)? {
                let forget = (image.whole(helper)?.iter())
                    .filter(|i| i.code() == Code::Call_rel32_64)
                    .map(|i| i.near_branch_target() as u32)
                    .find(|&f| forgets(f));
                if let Some(forget) = forget {
                    return Ok(Names { draw, of, forget });
                }
            }
        }
    }
    bail!("no figure forgets its name")
}

/// GuiObject and GuiButton watch their remote events on the server. Every
/// connection fires the signal at +8 before it adds the new listener.
fn gui_events(image: &Image) -> Result<Vec<u32>> {
    let method = |table: u32, slot: u32| {
        anyhow::Ok((*image.pe.derva::<u64>(table + 8 * slot)? - image.base) as u32)
    };
    let object = image.class(".?AVGuiObject@RBX@@")?;
    let button = image.class(".?AVGuiButton@RBX@@")?;
    // The button first calls the base implementation, then watches its
    // six additional events (five calls and a tail jump).
    let (gui, watch) = (128..150)
        .find_map(|slot| {
            let gui = method(object, slot).ok()?;
            let calls = image.calls(method(button, slot).ok()?).ok()?;
            let [base, watch, rest @ ..] = &calls[..] else {
                return None;
            };
            (*base == gui && rest == [*watch; 4]).then_some((gui, *watch))
        })
        .context("no GUI event subscriptions")?;
    let connected = image.nth_call(watch, 0)?;
    let code = image.whole(watch)?;
    ensure!(code.windows(2).any(|w| w[0].code() == Code::Add_rm64_imm8
        && w[0].op0_register() == Register::RCX
        && w[0].immediate8() == 40
        && w[1].is_call_near()
        && w[1].near_branch_target() == connected as u64));
    ensure!(
        code.iter()
            .any(|i| i.code() == Code::Mov_r64_rm64 && i.memory_displacement32() == 32)
    );
    let click = image.class(".?AV?$RemoteEventDesc@VGuiButton@RBX@@$$A6AXXZV?$remote_signal@$$A6AXXZ@rbx@@PEQ12@V34@@Reflection@RBX@@")?;
    let [at, add, jump, ..] = image.pieces(method(click, 7)?)?[..] else {
        bail!("no button event");
    };
    let fire = jump.near_branch_target() as u32;
    ensure!(
        at.mnemonic() == Mnemonic::Movsxd
            && add.op1_register() == Register::RDX
            && jump.is_jmp_short_or_near()
            && prologue(image, fire)? == 15
            && image
                .whole(method(click, 1)?)?
                .windows(2)
                .any(|w| w[0].mnemonic() == Mnemonic::Lea
                    && w[0].memory_displacement32() == 8
                    && w[1].is_call_near()
                    && w[1].near_branch_target() == fire as u64)
    );
    // The event descriptor is another template argument in newer builds.
    let types = AhoCorasick::new([
        ".?AV?$EventReplicator@VGuiObject@RBX@@",
        ".?AV?$EventReplicator@VGuiButton@RBX@@",
    ])?;
    let mut sites = vec![watch, fire];
    for &(base, data, writable) in &image.data_sections {
        if writable {
            for hit in types.find_iter(data) {
                sites.push(image.vftable(base + hit.start() as u32 - 16)?);
            }
        }
    }
    ensure!(sites.len() == 6);
    let [check] = image.calls_of(watch, connected)?[..] else {
        bail!("no watcher check")
    };
    sites.push(check);
    // Some builds inline one of GuiObject's seven subscriptions.
    let inline = image.calls_of(gui, connected)?;
    ensure!(image.calls_of(gui, watch)?.len() + inline.len() == 6);
    sites.extend(inline);
    Ok(sites)
}

fn trails(image: &Image) -> Result<Trails> {
    let method = |slot: u32| anyhow::Ok((*image.pe.derva::<u64>(slot)? - image.base) as u32);
    let provider = |class: &str| anyhow::Ok(image.class(class)? + 44 * 8);
    let provide = provider(".?AVTrail@RBX@@")?;
    ensure!(
        method(provide)? == method(provider(".?AVInstance@RBX@@")?)?,
        "{provide:#x} does not bring a provider"
    );
    let described = image.class(".?AV?$BoundFuncDesc@VTrail@RBX@@$$A6AXXZ$0A@V?$basic_string@DU?$char_traits@D@std@@V?$allocator@D@2@@std@@$0A@@Reflection@RBX@@")?;
    let cleared = image.lea_into(image.users_of(described)?[0], Register::RAX)?;
    // movsxd rcx,[rcx+signal]; add rcx,rdx; jmp
    let clears = image.class(".?AV?$RemoteEventDesc@VTrail@RBX@@$$A6AXXZV?$remote_signal@$$A6AXXZ@rbx@@PEQ12@V34@@Reflection@RBX@@")? + 7 * 8;
    ensure!(
        matches!(
            image.pieces(method(clears)?)?[..],
            [at, add, fire, ..] if at.mnemonic() == Mnemonic::Movsxd
                && add.op1_register() == Register::RDX
                && fire.mnemonic() == Mnemonic::Jmp
        ),
        "{clears:#x} fires no event"
    );
    let mut tables = image.vftables(image.text(".?AVTrailNode@Graphics@RBX@@")? - 16)?;
    tables.sort_unstable();
    let [_, (view, viewed), _, (stepped, step)] = tables[..] else {
        bail!("what draws a trail has {} vftables", tables.len());
    };
    let step = step + 2 * 8;
    let [_, push, ..] = image.calls(method(step)?)?[..] else {
        bail!("{step:#x} adds nothing to a trail");
    };
    let find = |code: &[Instruction], what: &str, is: &dyn Fn(&Instruction) -> bool| {
        (code.iter().find(|i| is(i)))
            .map(Instruction::memory_displacement32)
            .with_context(|| format!("no {what} of a trail"))
    };
    let from = |base: Register, code: Code| {
        move |i: &Instruction| i.code() == code && i.memory_base() == base
    };

    // lea rbx,[rcx+points]; ...; cmp [this+on],0; ...
    let code = image.pieces(push)?;
    let points = find(&code, "points", &from(Register::RCX, Code::Lea_r64_m))?;
    let on = (code.iter())
        .find(|i| i.code() == Code::Cmp_rm8_imm8)
        .context("a trail is never on")?;
    // The test may still use rcx after saving it for the later loads.
    let this = code
        .iter()
        .take_while(|i| *i != on)
        .find(|i| {
            on.memory_base() == Register::RCX
                && i.mnemonic() == Mnemonic::Mov
                && i.op1_register() == Register::RCX
                && i.op0_kind() == OpKind::Register
        })
        .map_or(on.memory_base(), Instruction::op0_register);
    let strand = find(&code, "strand", &from(this, Code::Mov_r32_rm32))
        .or_else(|_| image.value("/render/headless/effects/trails/strand"))?;
    let floats: Vec<u32> = (code.iter())
        .filter(|i| from(this, Code::Movss_xmm_xmmm32)(i))
        .map(Instruction::memory_displacement32)
        .collect();
    let [shortest, life, ..] = floats[..] else {
        bail!("{push:#x} asks for no length");
    };

    // The settings are taken over in: mov rax,[rcx+of]; movzx edx,[rax+enabled]; call; ...;
    // movss xmm6,[trail+lasts]; ...; mov eax,[trail+least]; mov [node+shortest],eax
    // How many methods stand before that one differs between versions.
    let (at, code, least) = (4..8)
        .find_map(|n| {
            let settings = *image.calls(method(viewed + n * 8).ok()?).ok()?.first()?;
            let code = image.whole(settings).ok()?;
            let least = (code.windows(2)).find(|w| {
                w[1].code() == Code::Mov_rm32_r32
                    && w[1].memory_displacement32() == shortest
                    && w[0].code() == Code::Mov_r32_rm32
                    && w[0].op0_register() == w[1].op1_register()
            })?[0];
            Some((viewed + n * 8, code, least))
        })
        .context("no settings of a trail")?;
    let lasts = (code.iter())
        .find(|i| i.code() == Code::Movss_xmm_xmmm32)
        .context("a trail lasts for no time")?;
    let ends = (code.iter())
        .filter(|i| from(least.memory_base(), Code::Mov_r64_rm64)(i))
        .map(Instruction::memory_displacement32)
        .filter(|&by| by != 0)
        .min()
        .context("a trail has no ends")?;
    let enabled = find(&code, "switch", &|i| i.code() == Code::Movzx_r32_rm8)?;
    let of = find(&code, "owner", &from(Register::RCX, Code::Mov_r64_rm64))?;

    // mov rdx,[rcx+held+8]; ...; cmp [end+parent],0; ...; movsd [this+places],xmm0; ...; mov [this+moves],al
    let place =
        (image.value("/render/headless/effects/trails/place")).or_else(|_| method(at + 21 * 8))?;
    let code = image.whole(place)?;
    let held = find(
        &code,
        "attachments",
        &from(Register::RCX, Code::Mov_r64_rm64),
    )?;
    let parent = find(&code, "parent", &|i| i.code() == Code::Cmp_rm64_imm8)?;
    let places = find(&code, "places", &|i| i.code() == Code::Movsd_xmmm64_xmm)?;
    let moves = find(&code, "place", &|i| i.code() == Code::Mov_rm8_r8)?;

    Ok(Trails {
        provide,
        cleared,
        cleared_prologue: prologue(image, cleared)?,
        clears,
        place,
        step,
        push,
        ends,
        lasts: lasts.memory_displacement32(),
        least: least.memory_displacement32(),
        enabled,
        parent,
        view,
        stepped,
        of,
        points,
        strand,
        moves: view + moves,
        on: on.memory_displacement32(),
        held: view + held - 8,
        places: view + places,
        shortest,
        life,
    })
}

/// The Insert Object model builds a sample of each class for its rows. The task
/// passes a reference to its weak pointer, then releases it and signals completion.
fn insert_object(image: &Image) -> Result<u32> {
    let rows = image.import_slot("Qt5Core.dll", "?endInsertRows@QAbstractItemModel@@IEAAXXZ")?;
    let mut found = Vec::new();
    for f in image.users("Studio.App.InsertObjectWidget.UnpreferredObjectTooltip")? {
        if !image.whole(f)?.iter().any(|i| {
            i.code() == Code::Call_rm64
                && i.is_ip_rel_memory_operand()
                && i.ip_rel_memory_address() == u64::from(rows)
        }) {
            continue;
        }
        let [task] = image.callers(f)?[..] else {
            continue;
        };
        for w in image.whole(task)?.windows(4) {
            if w[0].code() == Code::Lea_r64_m
                && w[0].op0_register() == Register::RCX
                && w[0].memory_base() == Register::RSP
                && w[1].code() == Code::Call_rel32_64
                && w[1].len() == 5
                && w[1].near_branch64() == u64::from(f)
                && w[2].mnemonic() == Mnemonic::Nop
                && w[3].code() == Code::Mov_r64_rm64
                && w[3].memory_base() == Register::RSP
                && w[3].memory_displacement64() == w[0].memory_displacement64()
            {
                found.push(w[1].ip32());
            }
        }
    }
    let [call] = found[..] else {
        bail!("{} calls fill the Insert Object menu", found.len());
    };
    Ok(call)
}

/// See `Headless::descriptions`.
fn descriptions(image: &Image) -> Result<([u32; 7], Option<u32>)> {
    let global = |i: &Instruction| {
        (i.code() == Code::Mov_r64_rm64 && i.is_ip_rel_memory_operand())
            .then(|| i.ip_rel_memory_address() as u32)
    };
    let member = |i: &Instruction, base: Register, at: u64| {
        i.code() == Code::Mov_r64_rm64 && i.memory_base() == base && i.memory_displacement64() == at
    };
    let give = image.user("ReflectionMetadata.xml")?;
    let next = image.user("[FLog::FbxMemoryAllocator] Studio::FbxMemoryAllocator::initialize()")?;
    let [start] = image.callers(next)?[..] else {
        bail!("{next:#x} has several callers");
    };
    let code = image.whole(start)?;
    let call = |to| {
        let mut calls = code.iter();
        calls.position(|i| i.code() == Code::Call_rel32_64 && i.near_branch64() == u64::from(to))
    };
    let (Some(given), Some(end)) = (call(give), call(next)) else {
        bail!("{start:#x} does not read the descriptions");
    };
    let skip = (code[..given].windows(3))
        .find(|w| w[2].code() == Code::Je_rel32_64 && w[2].near_branch64() == code[end].ip())
        .context("no way around the descriptions")?;
    let marked = global(&skip[0]).context("no member to mark")?;
    let find = (code[given + 1..end].iter())
        .find(|i| i.code() == Code::Call_rel32_64)
        .context("nothing looks for the member")?;
    let (mark, field) = (code[given..end].windows(6))
        .find_map(|w| {
            let field = w[1].memory_displacement32();
            (matches!(field, 0xb0 | 0xb8)
                && member(&w[1], w[0].op0_register(), field.into())
                && w[1].op0_register() == Register::RCX
                && member(&w[2], Register::RCX, 0)
                && w[2].op0_register() == Register::RAX
                && w[5].code() == Code::Call_rm64
                && w[5].memory_base() == Register::RAX
                && w[5].memory_displacement64() == 0x20)
                .then(|| global(&w[0]).map(|mark| (mark, field)))?
        })
        .context("the mark is made in another way")?;

    let often = "[FLog::InsertObjectUtils] Insert Object Frequently Used Section Failed to get Metadata for {}";
    let [hidden] = image.callers(image.user(often)?)?[..] else {
        bail!("several lists of what is often inserted");
    };
    let find = find.near_branch64() as u32;
    let n = prologue(image, give)?.into();
    Ok((
        [skip[2].ip32(), marked, give, n, find, mark, hidden],
        (field != 0xb8).then_some(field),
    ))
}

/// The dialog compares its model with the incoming shared pointer. The equal
/// path drops the argument without changing the model or rebuilding the list.
fn insert_service(image: &Image) -> Result<u32> {
    let clear = image.import_slot("Qt5Widgets.dll", "?clear@QListWidget@@QEAAXXZ")?;
    let redraw = image.users("1redrawDialog()")?;
    let mut found = Vec::new();
    for caller in image.users("insertServiceAction")? {
        let calls = image.calls(caller)?;
        for &f in redraw.iter().filter(|f| calls.contains(f)) {
            for w in image.whole(f)?.windows(10) {
                if w[0].code() == Code::Mov_r64_rm64
                    && w[0].memory_base() == Register::RDX
                    && w[0].memory_displacement64() == 0
                    && w[1].code() == Code::Cmp_rm64_r64
                    && w[1].memory_base() == Register::RCX
                    && w[1].op1_register() == w[0].op0_register()
                    && w[2].code() == Code::Jne_rel8_64
                    && w[2].len() == 2
                    && w[2].near_branch64() == w[8].ip()
                    && w[3].code() == Code::Mov_r64_rm64
                    && w[3].memory_base() == Register::RDX
                    && w[3].memory_displacement64() == 8
                    && w[7].mnemonic() == Mnemonic::Jmp
                    && w[9].code() == Code::Call_rm64
                    && w[9].is_ip_rel_memory_operand()
                    && w[9].ip_rel_memory_address() == u64::from(clear)
                {
                    found.push(w[2].ip32());
                }
            }
        }
    }
    let [branch] = found[..] else {
        bail!("{} branches rebuild the Insert Service dialog", found.len());
    };
    Ok(branch)
}

/// TextScaled calls layout in the search loop and again at the selected size.
/// Read past the int3 on the error path to see both. Layout's font lookup
/// calls findProviderForGrapheme and spans several unwind ranges.
fn fit_font(image: &Image) -> Result<[u32; 4]> {
    let layout = image.user("Fallback font was not loaded.")?;
    let find = image.user("Attempted to call findProviderForGrapheme without any fonts loaded")?;
    let calls =
        |i: &Instruction, target: u32| i.is_call_near() && i.near_branch64() as u32 == target;
    let fits: Vec<_> = image
        .callers(layout)?
        .into_iter()
        .filter(|&f| {
            image
                .whole(f)
                .is_ok_and(|c| c.iter().filter(|i| calls(i, layout)).count() == 2)
        })
        .collect();
    let [fit] = fits[..] else {
        bail!("no unique TextScaled search")
    };
    let mut providers: Vec<_> = image
        .whole(layout)?
        .iter()
        .filter(|i| i.is_call_near())
        .map(|i| i.near_branch64() as u32)
        .filter(|&p| {
            image
                .pieces(p)
                .is_ok_and(|c| c.iter().any(|i| calls(i, find)))
        })
        .collect();
    providers.sort_unstable();
    providers.dedup();
    let [provider] = providers[..] else {
        bail!("no unique text provider lookup")
    };
    Ok([
        fit,
        prologue(image, fit)?.into(),
        provider,
        prologue(image, provider)?.into(),
    ])
}

fn shaping_buffer(image: &Image) -> Result<(u32, u32)> {
    let layout = image.whole(image.user("Fallback font was not loaded.")?)?;
    let init = layout
        .windows(4)
        .find(|w| {
            w[0].code() == Code::Cmp_rm64_imm8
                && w[0].immediate8() == 0
                && w[1].mnemonic() == Mnemonic::Jne
                && w[1].near_branch64() == w[3].next_ip()
                && w[2].is_call_near()
                && w[3].code() == Code::Mov_rm64_r64
                && w[3].op1_register() == Register::RAX
                && w[3].memory_base() == w[0].memory_base()
                && w[3].memory_displacement32() == w[0].memory_displacement32()
        })
        .context("no lazy shaping buffer")?;
    let field = init[3].memory_displacement32();
    let create = image.whole(init[2].near_branch64() as u32)?;
    ensure!(
        create.iter().any(|i| i.code() == Code::Mov_r32_imm32
            && i.op0_register() == Register::EDX
            && i.immediate32() == 216),
        "unknown shaping buffer"
    );
    let destroy = create.last().unwrap().next_ip32().next_multiple_of(16);
    Ok((field, destroy))
}

/// The typesetter makes a HarfBuzz buffer on first use. Check that its destructor
/// still skips that field but releases the next one. HarfBuzz's destroy follows
/// create and frees the glyph info and position arrays with the same allocator.
fn typesetter(image: &Image) -> Result<[u32; 4]> {
    // Both shared_ptr deleters adjust this and jump to the same non-deleting destructor.
    let slot = image.class(".?AV?$_Ref_count_obj2@VTypesetter@RBX@@@std@@")?;
    let thunk = (*image.pe.derva::<u64>(slot)? - image.base) as u32;
    let code = image.pieces(thunk)?;
    let [adjust, jump] = code.as_slice() else {
        bail!("unknown shared typesetter deleter");
    };
    ensure!(
        adjust.code() == Code::Add_rm64_imm8
            && adjust.op0_register() == Register::RCX
            && jump.code() == Code::Jmp_rel32_64,
        "no typesetter destructor"
    );
    let drop = jump.near_branch64() as u32;
    let (field, destroy) = shaping_buffer(image)?;
    let destructor = image.whole(drop)?;
    let vtable = image.class(".?AVTypesetter@RBX@@")?;
    let touches = |at| destructor.iter().any(|i| i.memory_displacement32() == at);
    ensure!(
        destructor
            .iter()
            .any(|i| i.is_ip_rel_memory_operand() && i.ip_rel_memory_address() == u64::from(vtable))
            && field == 0x90
            && !touches(field) && touches(field + 8),
        "typesetter cleanup changed"
    );
    let code = image.pieces(destroy)?;
    let frees = |at| {
        code.windows(2)
            .find(|w| {
                w[0].code() == Code::Mov_r64_rm64
                    && w[0].op0_register() == Register::RCX
                    && w[0].memory_base() == Register::RBX
                    && w[0].memory_displacement32() == at
                    && w[1].is_call_near()
            })
            .map(|w| w[1].near_branch64())
    };
    ensure!(
        frees(0x70).is_some()
            && frees(0x70) == frees(0x80)
            && code
                .iter()
                .any(|i| i.mnemonic() == Mnemonic::Xadd && i.has_lock_prefix()),
        "no matching shaping buffer release"
    );
    Ok([drop, prologue(image, drop)?.into(), field, destroy])
}

/// The renderer's counters under Stats point into the `FrameRateManager` that is their parent.
/// Each class is known from the constructor that takes such a pointer, the children from the
/// loop with which the destructor of `Instance` leaves them, and the two slots from the
/// function that gives an Instance another parent.
fn counters(image: &Image) -> Result<[u32; 9]> {
    let owner = image.class(".?AVFrameRateManagerStatsItem@Graphics@RBX@@")?;
    let virtuals = |code: &[Instruction]| -> Vec<_> {
        (code.iter().enumerate())
            .filter(|(_, i)| {
                i.code() == Code::Call_rm64
                    && !i.is_ip_rel_memory_operand()
                    && i.memory_displacement32() >= 16
            })
            .map(|(n, i)| (n, i.memory_displacement32()))
            .collect()
    };
    // It asks whether this one and its new parent agree, then calls what makes the change.
    let code = image.whole(image.user(
        "[FLog::InstanceTreeManipulation] Instance %p: Setting parent to: %p. Old parent: %p",
    )?)?;
    let asks = virtuals(&code);
    let [(_, moves), (_, b), (_, c), (last, d)] = asks[..] else {
        bail!("{} questions before a new parent", asks.len());
    };
    ensure!(
        b == moves + 8 && d == c + 8,
        "other questions before a new parent"
    );
    let change = code[last + 1..]
        .iter()
        .find(|i| i.is_call_near())
        .context("nothing changes the parent")?;
    // It tells the old parent before and after, then the new one.
    let tells = virtuals(&image.whole(change.near_branch64() as u32)?);
    let [(_, leaves), (_, left), (_, came)] = tells[..] else {
        bail!("a new parent is told to {} others", tells.len());
    };
    ensure!(
        left == leaves + 8 && came == leaves - 8,
        "the parents are told in another way"
    );
    let instance = image.class(".?AVInstance@RBX@@")?;
    let drop = (*image.pe.derva::<u64>(instance)? - image.base) as u32;
    let code = image.whole(image.nth_call(drop, 0)?)?;
    // mov rcx,[this+children]; test rcx,rcx; je; mov rdx,[rcx+8]; mov rcx,[rcx]
    let loads = |i: &Instruction, to| i.code() == Code::Mov_r64_rm64 && i.op0_register() == to;
    let of =
        |i: &Instruction, at| i.memory_base() == Register::RCX && i.memory_displacement32() == at;
    let children = code
        .windows(5)
        .find(|w| {
            loads(&w[0], Register::RCX)
                && w[2].mnemonic() == Mnemonic::Je
                && loads(&w[3], Register::RDX)
                && of(&w[3], 8)
                && loads(&w[4], Register::RCX)
                && of(&w[4], 0)
        })
        .context("an Instance lets go of its children in another way")?[0]
        .memory_displacement32();
    ensure!(
        code.iter().any(|i| i.code() == Code::Add_rm64_imm8
            && i.op0_register() == Register::RCX
            && i.immediate8() == 16),
        "the children are kept in another way"
    );
    let mut known = None;
    let mut kinds = [0; 4];
    // bool, int, unsigned and double
    for (kind, name) in kinds.iter_mut().zip(["_N", "H", "I", "N"]) {
        *kind = image.class(&format!(".?AV?$TypedStatsItem@{name}@Stats@RBX@@"))?;
        // lea rax,[plain]; mov [counter+from],rax; mov [counter+from+8],pointer
        let mut made = Vec::new();
        for f in image.users_of(*kind)? {
            made.extend(image.whole(f)?.windows(3).filter_map(|w| {
                let from = w[1].memory_displacement32();
                let stores = |i: &Instruction| i.code() == Code::Mov_rm64_r64;
                (w[0].mnemonic() == Mnemonic::Lea
                    && w[0].is_ip_rel_memory_operand()
                    && image.is_code(w[0].ip_rel_memory_address() as u32)
                    && stores(&w[1])
                    && w[1].op1_register() == w[0].op0_register()
                    && stores(&w[2])
                    && w[2].memory_base() == w[1].memory_base()
                    && w[2].memory_displacement32() == from + 8)
                    .then(|| (from, w[0].ip_rel_memory_address() as u32))
            }));
        }
        let [made] = made[..] else {
            bail!("{} ways to make a counter of type {name}", made.len());
        };
        ensure!(
            *known.get_or_insert(made) == made,
            "the counters differ in how they get their number"
        );
    }
    let (from, plain) = known.unwrap();
    let code = image.whole(plain)?;
    ensure!(
        matches!(code[..], [get, ret, ..] if get.code() == Code::Mov_r64_rm64
            && get.op0_register() == Register::RAX
            && get.op1_register() == Register::RCX
            && ret.code() == Code::Retnq),
        "a counter does not read its pointer as it is"
    );
    let [a, b, c, d] = kinds;
    let (moves, leaves) = (owner + moves, owner + leaves);
    Ok([moves, leaves, children, from, plain, a, b, c, d])
}

/// A new request stores its future, asks the renderer about the device, then
/// stores a copy of the request. The query borrows the source and the promise.
fn video(image: &Image) -> Result<[u32; 5]> {
    let start = image.user("[DFLog::VideoScreenCaptureService] new request with trigger: {}")?;
    let code = image.pieces(start)?;
    let fields = code
        .windows(3)
        .filter(|w| w[0].code() == Code::Lea_r64_m && w[0].memory_base() == Register::R14)
        .collect::<Vec<_>>();
    let [future, signal, request] = fields[..] else {
        bail!("no video request fields")
    };
    ensure!(
        future[0].op0_register() == Register::RBX
            && future[1].code() == Code::Cmp_rm8_imm8
            && future[1].memory_base() == Register::RBX
            && future[1].memory_displacement32() == 32
            && signal[0].op0_register() == Register::RCX
            && signal[1].op0_register() == Register::RDX
            && signal[2].is_call_near()
            && request[0].op0_register() == Register::RCX
    );
    let source = code
        .iter()
        .find(|i| {
            i.code() == Code::Mov_r64_rm64
                && i.memory_base() == Register::RSI
                && i.op0_register() == Register::RDX
        })
        .context("no video source")?;
    Ok([
        request[0].memory_displacement32(),
        signal[0].memory_displacement32(),
        future[0].memory_displacement32(),
        source.memory_displacement32(),
        signal[2].near_branch_target() as u32,
    ])
}

/// Like the screen service, each lookup calls the service index and then the
/// same find and create functions. Its factory jumps to the class constructor.
fn view_services(image: &Image, screen: u32) -> Result<([u32; 6], u32, [u32; 4])> {
    let find = image.nth_call(screen, 1)?;
    let create = image.nth_call(screen, 3)?;
    // The video service can now have extra calls around the lookup. Still require its
    // service index and a factory that jumps to its own constructor.
    let video = image.value("/render/headless/view_services/5").ok();
    let mut getters = Vec::new();
    for f in image.callers(find)? {
        let calls = image.calls(f)?;
        if ((calls.get(1) == Some(&find) && calls.get(3) == Some(&create)) || Some(f) == video)
            && let Ok(factory) = image.lea_into(f, Register::RCX)
            && let Ok(ctor) = image.tail_jump(factory)
        {
            getters.push((f, ctor));
        }
    }
    let service = |name| -> Result<u32> {
        let constructors = image.users_of(image.class(&format!(".?AV{name}@RBX@@"))?)?;
        let mut found = getters
            .iter()
            .filter(|(_, ctor)| constructors.contains(ctor));
        let &(get, _) = found.next().with_context(|| format!("no {name} lookup"))?;
        ensure!(found.next().is_none(), "multiple {name} lookups");
        Ok(get)
    };
    let services = [
        service("MeshContentProvider")?,
        service("SolidModelContentProvider")?,
        service("HSRDataContentProvider")?,
        service("ControllerService")?,
        service("TextBoxService")?,
        service("VideoScreenCaptureService")?,
    ];
    let lod = without("LOD data service", service("LodDataService")).unwrap_or_default();
    let before_plugin = || -> Result<_> {
        let run = image.user("StudioPluginLoading/RunPlugin/{}/{}")?;
        Ok([
            run,
            prologue(image, run)?.into(),
            model_kind(image, run)?,
            service("Lighting")?,
        ])
    };
    let lighting = without("lighting before plugins", before_plugin()).unwrap_or_default();
    Ok((services, lod, lighting))
}

/// The renderer's frame callback draws the panels of its DataModel and of its fallback.
/// Each asks the panel manager (virtual 3) for that model's widgets, then the view (11)
/// to draw each enabled one. The manager comes from the context just before the throttle.
fn panels(image: &Image, renderer: u32) -> Result<u32> {
    let code = image.whole(renderer)?;
    ensure!(
        code.windows(2).any(|w| {
            w[0].memory_base() == Register::RDX
                && w[0].memory_displacement32() == 0x20
                && w[1].memory_base() == Register::RCX
                && w[1].memory_displacement32() == 0x10
        }),
        "no panel manager in the renderer"
    );
    let table = code
        .iter()
        .find(|i| i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand())
        .context("no frame callback")?
        .ip_rel_memory_address() as u32;
    let callback = image
        .pe
        .derva::<u64>(table)?
        .checked_sub(image.base)
        .context("no frame method")?;
    let frame = image.whole(image.tail_jump(u32::try_from(callback)?)?)?;
    let calls = frame
        .iter()
        .filter(|i| i.is_call_near())
        .map(|i| i.near_branch64() as u32);
    let mut draws = calls.filter(|&f| {
        image.whole(f).is_ok_and(|code| {
            let mut methods = code
                .iter()
                .filter(|i| i.code() == Code::Call_rm64 && i.op0_kind() == OpKind::Memory);
            [3, 11].into_iter().all(|slot| {
                methods
                    .next()
                    .is_some_and(|i| i.memory_displacement32() == 8 * slot)
            })
        })
    });
    let (Some(a), Some(b), None) = (draws.next(), draws.next(), draws.next()) else {
        bail!("no pair of calls to draw plugin panels");
    };
    ensure!(a == b, "the panel methods differ");
    Ok(a)
}

/// Restore looks up the DataModel of a panel by the prefix of its Qt name. The other
/// caller of that lookup visits the open docks and hides the ones off view.
fn dock_layout(image: &Image) -> Result<(u32, u8)> {
    let restore = image.user("[FLog::StudioDocking] Restore Lua Panel: {}")?;
    let model = image.nth_call(restore, 2)?;
    let closed = image.import_slot(
        "QtitanDocking.dll",
        "?isClosed@DockWidgetPanel@Qtitan@@QEBA_NXZ",
    )?;
    let mut callers = image.callers(model)?;
    callers.retain(|&f| f != restore);
    let [layout] = callers[..] else {
        bail!("no single dock layout method");
    };
    ensure!(
        image.whole(layout)?.iter().any(|i| {
            i.code() == Code::Call_rm64
                && i.is_ip_rel_memory_operand()
                && i.ip_rel_memory_address() == u64::from(closed)
        }),
        "no test for closed docks"
    );
    Ok((layout, prologue(image, layout)?))
}

/// A scope does the same as `borrow` and holds the DataModel too, so it calls more.
fn borrow(image: &Image) -> Result<[u32; 2]> {
    let mut lend = image.users("onWriteBorrow > currentThreadId: {}, history: {}")?;
    let calls = |f: u32| image.calls(f).map_or(0, |c| c.len());
    lend.sort_by_key(|&f| calls(f));
    let [borrow, scope] = lend[..] else {
        bail!("{} functions borrow it", lend.len());
    };
    let give_back = image.user("onWriteReturn >  currentThreadId: {}, returning thread id: {}, expected returning thread id: {}, history: {}")?;
    ensure!(calls(borrow) < calls(scope), "neither is a scope");
    Ok([borrow, give_back])
}

/// Four functions make the tree of a ScreenGui. The two for input bring it up to date right after
/// that, the two for `GetGuiObjectsAtPosition` and `GetGuiObjectsInCircle` leave that to the frames.
fn gui_tree(image: &Image) -> Result<[u32; 4]> {
    let make = image.user("initializeQuadTree")?;
    let mut uses = Vec::new();
    for f in image.callers(make)? {
        let mut calls = image.calls(f)?.into_iter().skip_while(|&c| c != make);
        let [at] = image.calls_of(f, make)?[..] else {
            bail!("{f:#x} makes it more than once");
        };
        uses.push((calls.nth(1).context("nothing after that")?, at));
    }
    uses.sort_unstable();
    let twice = uses.windows(2).position(|w| w[0].0 == w[1].0);
    let first = twice.context("nothing brings it up to date")?;
    let update = uses[first].0;
    uses.drain(first..first + 2);
    let [(a, one), (b, two)] = uses[..] else {
        bail!("{} functions ask it", uses.len());
    };
    ensure!(a != update && a != b, "no two ways to ask it");
    Ok([update, prologue(image, update)?.into(), one, two])
}

/// An interface that Studio draws passes itself, or the PlayerGui it is in, on to a function that draws
/// the picture around the selected object, or has another one selected if nobody can see it.
fn selection(image: &Image) -> Result<[u32; 10]> {
    for visible in image.users("isCurrentlyVisible")? {
        for keep in image.calling(visible)? {
            let ways = image.calling(keep)?;
            let [a, b] = ways[..] else {
                continue;
            };
            let draws = image.calling(a)?;
            let [draw] = draws[..] else {
                continue;
            };
            if image.calling(b)? != draws {
                continue;
            }
            // service, selected, its interface, a PluginGui's class, way one, a PlayerGui's class, way two
            let calls = image.calls(draw)?;
            let found = calls
                .windows(7)
                .find(|w| [w[4], w[6]] == [a, b] || [w[4], w[6]] == [b, a])
                .context("an interface draws its selection differently")?;
            let &[service, selected, gui, _, _, class, way] = found else {
                unreachable!()
            };
            let call = |code: &[Instruction], to: u32| {
                let near =
                    |i: &Instruction| i.is_call_near() && i.near_branch_target() as u32 == to;
                code.iter().position(near).context("no such call")
            };
            let code = image.pieces(keep)?;
            let picture = code[call(&code, visible)? + 1..]
                .iter()
                .find(|i| i.is_call_near())
                .context("no picture for the selection")?
                .ip32();
            let code = image.pieces(visible)?;
            let enabled = (code[call(&code, gui)?..].iter().take(6))
                .find(|i| i.code() == Code::Cmp_rm8_imm8 && i.immediate8() == 0)
                .context("it does not ask if the interface is enabled")?
                .memory_displacement32();
            // Every class has the number of its first descendant and how many there are.
            let code = image.whole(draw)?;
            let at = call(&code, class)?;
            let kind = code[at - 1];
            let numbers: Vec<_> = (code[at..].iter().take(8))
                .filter(|i| i.code() == Code::Movzx_r32_rm16)
                .map(|i| i.memory_displacement32())
                .collect();
            let [own, first, count] = numbers[..] else {
                bail!("a class has {} numbers", numbers.len());
            };
            ensure!(
                kind.code() == Code::Mov_r64_rm64 && own == first && count == first + 2,
                "classes have other numbers"
            );
            let kind = kind.memory_displacement32();
            return Ok([
                picture, service, selected, gui, class, way, enabled, kind, first, count,
            ]);
        }
    }
    bail!("no interface looks after its selection")
}

/// The extra measurements on engines that also scroll a set text.
fn cursor_steps(
    image: &Image,
    code: &[Instruction],
    calls: &[usize],
    moves: usize,
) -> Result<([u32; 8], Option<[u32; 2]>)> {
    let target = |i: &Instruction| i.near_branch_target() as u32;
    ensure!(moves > 6, "a text moves before it is measured");
    let before = |n: usize| target(&code[calls[moves - n]]);
    let [cursor, slide] = [1, 0].map(before);
    // A newer layout draws from a copy of the selection. If the second
    // index is stale it resets both ends and marks the result as a caret.
    let indices = if before(6) == before(5) {
        None
    } else {
        ensure!(moves > 8, "no room before cursor lookup");
        let [a, b] = [3, 2].map(|n| calls[moves - n]);
        let copy = &code[calls[moves - 4]..a];
        let write = &code[b + 1..calls[moves - 1]];
        let out = write.get(1).context("no cursor index")?;
        let slot = out.memory_displacement32();
        let set = |i: &Instruction, at, op| {
            i.code() == op
                && i.memory_base() == out.memory_base()
                && i.memory_displacement32() == slot.wrapping_add(at)
        };
        let chunk = |at| {
            copy.windows(2).any(|w| {
                w[0].code() == Code::Movups_xmm_xmmm128
                    && w[0].memory_base() == Register::RAX
                    && w[0].memory_displacement32() == at
                    && set(&w[1], at, Code::Movaps_xmmm128_xmm)
            })
        };
        ensure!(
            [0, 16, 32, 48].into_iter().all(chunk)
                && copy.iter().any(|i| set(i, 64, Code::Mov_rm32_r32))
                && copy
                    .iter()
                    .any(|i| set(i, 4, Code::Mov_r32_rm32) && i.op0_register() == Register::EDX)
                && set(&write[0], 4, Code::Mov_rm32_r32)
                && set(out, 0, Code::Mov_rm32_r32)
                && write
                    .get(2)
                    .is_some_and(|i| set(i, 12, Code::Mov_rm8_imm8) && i.immediate8() == 1)
                && code[a + 1].mnemonic() == Mnemonic::Cmp
                && code[a + 2].mnemonic() == Mnemonic::Je
                && code[a + 2].near_branch_target() == write[2].next_ip(),
            "different cursor selection"
        );
        let pair = [before(3), before(2)];
        for f in pair {
            let convert = image.whole(f)?;
            ensure!(
                [8, 0x33a].iter().all(|&at| convert.iter().any(|i| {
                    i.memory_base() == Register::RCX && i.memory_displacement32() == at
                })) && convert.iter().any(|i| i.op1_register() == Register::EDX),
                "different cursor conversion"
            );
        }
        Some(pair)
    };
    let extra = if indices.is_some() { 2 } else { 0 };
    let [whole, again, fit, size, letters] = [6, 5, 4, 3, 2].map(|n| before(extra + n));
    ensure!(whole == again, "a text's room is rounded differently");
    let end = calls[moves];
    let text = code[end + 1].memory_base();
    let fields = [
        (0x10, 8),
        (0x240, 4),
        (0x244, 4),
        (0x248, 4),
        (0x24c, 4),
        (0x274, 4),
        (0x278, 4),
        (0x280, 4),
        (0x326, 1),
        (0x327, 1),
        (0x32e, 1),
        (0x33a, 1),
    ];
    for (at, bytes) in fields {
        ensure!(
            code[calls[0]..end].iter().any(|i| i.memory_base() == text
                && i.memory_displacement32() == at
                && i.memory_size().size() == bytes),
            "a text has no field {at:#x}"
        );
    }
    let open = (code[..calls[0]].iter())
        .rfind(|i| i.code() == Code::Lea_r64_m && i.op0_register() == Register::RCX)
        .context("no fonts for a text")?;
    let held = open.memory_displacement32().wrapping_add(8);
    let unlock = (calls[moves..].iter())
        .find(|&&n| {
            code[n - 1].mnemonic() == Mnemonic::Mov
                && code[n - 1].op1_kind() == OpKind::Memory
                && code[n - 1].memory_displacement32() == held
                && code[n - 1].memory_base() == open.memory_base()
        })
        .context("the fonts stay locked")?;
    let (lock, unlock) = (target(&code[calls[0]]), target(&code[*unlock]));

    Ok((
        [lock, unlock, whole, fit, size, letters, cursor, slide],
        indices,
    ))
}

/// Studio draws a text in steps: it measures the text and its cursor, moves the text so that the
/// cursor shows, and then takes that place to draw the letters at.
fn slides(image: &Image) -> Result<(Vec<u32>, u32, Option<[u32; 2]>)> {
    let method = |slot| anyhow::Ok(image.pe.derva::<u64>(slot)?.wrapping_sub(image.base) as u32);
    let target = |i: &Instruction| i.near_branch_target() as u32;
    let near = |code: &[Instruction]| -> Vec<usize> {
        (0..code.len())
            .filter(|&n| code[n].is_call_near())
            .collect()
    };
    let field = |i: &Instruction, kind: Mnemonic, at: u32| {
        i.mnemonic() == kind && i.op1_kind() == OpKind::Memory && i.memory_displacement32() == at
    };
    let table = image.class(".?AVAdornRender@Graphics@RBX@@")?;
    let mut found = Vec::new();
    let mut lines_only = Vec::new();
    for slot in 0..96 {
        let Some(draw) = (method(table + slot * 8).ok()).filter(|&f| image.is_code(f)) else {
            break;
        };
        for step in image.calls(draw)? {
            let code = image.whole(step)?;
            let calls = near(&code);
            let moves = calls.iter().position(|&n| {
                code.get(n + 1..n + 3).is_some_and(|w| {
                    field(&w[0], Mnemonic::Movss, 0x294) && field(&w[1], Mnemonic::Movss, 0x298)
                })
            });
            if let Some(moves) = moves {
                found.push((slot, draw, code, calls, moves));
            } else if code.iter().any(|i| field(i, Mnemonic::Movss, 0x240))
                && [0x326, 0x327].into_iter().all(|d| {
                    code.iter()
                        .any(|i| i.code() == Code::Cmp_rm8_imm8 && i.memory_displacement32() == d)
                })
                && !code
                    .iter()
                    .any(|i| matches!(i.memory_displacement32(), 0x294 | 0x298 | 0x33a))
            {
                lines_only.push((slot, draw));
            }
        }
    }
    let (takes, draw, set, indices) = match &found[..] {
        [(takes, draw, code, calls, moves)] => {
            let (set, indices) = cursor_steps(image, code, calls, *moves)?;
            (*takes, *draw, Some(set), indices)
        }
        [] if lines_only.len() == 1 => {
            let (takes, draw) = lines_only[0];
            (takes, draw, None, None)
        }
        _ => bail!("no single text layout"),
    };
    let slide = set.map(|s| s[7]);
    // A switch of Studio's has it place the lines instead, and then move these.
    let mut ways = Vec::new();
    for step in image.calls(draw)? {
        for pair in image.calls(step)?.windows(2) {
            let code = image.pieces_in(pair[1], 0x800)?;
            let moves = |at| {
                code.iter()
                    .any(|i| i.code() == Code::Movss_xmmm32_xmm && i.memory_displacement32() == at)
            };
            if Some(pair[1]) != slide && moves(0x294) && moves(0x298) {
                ways.push((step, pair[0], pair[1]));
            }
        }
    }
    ways.dedup();
    let [(step, lines, shift)] = ways[..] else {
        bail!("{} places move the lines of a text", ways.len());
    };
    let code = image.whole(step)?;
    let scaled = |f: &u32| {
        image.pieces(*f).is_ok_and(|code| {
            code.iter().any(|i| field(i, Mnemonic::Mov, 0x1f0))
                && code.iter().any(|i| field(i, Mnemonic::Movss, 0x2c))
        })
    };
    ensure!(
        [0x2f0, 0x2fc]
            .iter()
            .all(|&at| (code.iter()).any(|i| field(i, Mnemonic::Movss, at)))
            && image.calls(step)?.iter().any(scaled),
        "a line is as high as something else"
    );
    let code = image.pieces_in(lines, 0x800)?;
    ensure!(
        [(0x20, 8), (0x28, 4), (0x2c, 4), (0xd8, 8), (0xe0, 4)]
            .iter()
            .all(|&(at, bytes)| code
                .iter()
                .any(|i| field(i, Mnemonic::Mov, at) && i.memory_size().size() == bytes)),
        "the lines of a text are kept differently"
    );

    let code = image.whole(draw)?;
    let mut asked = (0..code.len())
        .filter(|&n| {
            field(&code[n], Mnemonic::Mov, 0x240) && code[n + 1].mnemonic() == Mnemonic::And
        })
        .filter_map(|n| (n..code.len()).find(|&n| code[n].is_call_near()));
    let (Some(there), Some(get)) = (asked.next(), asked.next()) else {
        bail!("a text's fonts come from elsewhere");
    };
    let loads = |f: u32, fields: &[u32]| -> Result<bool> {
        let code = image.pieces(f)?;
        Ok(code.len() == fields.len() + 1
            && (code.iter().zip(fields)).all(|(i, &at)| field(i, Mnemonic::Mov, at)))
    };
    let next: Vec<_> = (code[get + 1..].iter())
        .filter(|i| i.is_call_near())
        .take(2)
        .map(target)
        .collect();
    ensure!(
        loads(next[0], &[0x10])? && loads(next[1], &[0x10, 8])?,
        "a text's fonts are kept differently"
    );
    for way in [0x28, 0x30] {
        ensure!(
            code.iter()
                .any(|i| i.is_call_near_indirect() && i.memory_displacement32() == way),
            "a text is laid out differently"
        );
    }
    let [there, get] = [there, get].map(|n| target(&code[n]));

    let parts = image.vftables(image.text(".?AVTextBox@RBX@@")? - 16)?;
    let part = |at| {
        let part = parts.iter().find(|p| p.0 == at);
        part.map(|p| p.1).context("a TextBox has other parts")
    };
    // The part moves as the parent class grows. Only the measure method
    // calls a function that takes the addresses of both part and layout.
    let mut measures = Vec::new();
    for &(offset, table) in &parts {
        let Ok(run) = image.method(table, 1) else {
            continue;
        };
        for f in image.calls(run)? {
            let code = image.whole(f)?;
            if [offset, offset + 0x50].iter().all(|&at| {
                code.iter()
                    .any(|i| i.code() == Code::Lea_r64_m && i.memory_displacement32() == at)
            }) {
                measures.push(offset);
                break;
            }
        }
    }
    let [measure] = measures[..] else {
        bail!("no unique TextBox measure method")
    };
    let layout = measure + 0x50;
    // As a box is drawn, one step passes its text on to the canvas.
    let mut steps = Vec::new();
    for slot in 0..8 {
        for step in image.calls(method(part(0xb8)? + slot * 8)?)? {
            let own = |i: &Instruction| {
                i.code() == Code::Lea_r64_m
                    && i.memory_base() == Register::RCX
                    && i.memory_displacement32() == layout
            };
            // The call into the canvas can be in a later unwind range.
            let body = image.pieces(step)?;
            if !body.iter().any(own) {
                continue;
            }
            for pass in body.iter().filter(|i| i.is_call_near()).map(target) {
                let to = |i: &Instruction| {
                    i.is_call_near_indirect() && i.memory_displacement32() == takes * 8
                };
                if image.pieces(pass)?.iter().any(to) {
                    steps.push(step);
                }
            }
        }
    }
    let [step] = steps[..] else {
        bail!("{} steps draw the text of a box", steps.len());
    };
    // The mouse finds a letter by how far the text was moved.
    let mut finds = Vec::new();
    let mut inputs = Vec::new();
    for slot in 96..160 {
        let Some(f) = (method(part(0)? + slot * 8).ok()).filter(|&f| image.is_code(f)) else {
            break;
        };
        let calls = image.calls(f)?;
        for &f in &calls {
            if Some(f) != slide && !finds.contains(&f) {
                let code = image.whole(f)?;
                let reads = |at| code.iter().any(|i| field(i, Mnemonic::Movss, at));
                let moved = if set.is_some() {
                    reads(0x294) && reads(0x298)
                } else {
                    // This path uses the unshifted rectangle for set text.
                    [0x250, 0x254, 0x258, 0x25c].into_iter().all(reads)
                        && !reads(0x294)
                        && !reads(0x298)
                };
                if moved && reads(0x260) {
                    finds.push(f);
                }
            }
        }
        inputs.push(calls);
    }
    let [find] = finds[..] else {
        bail!("{} functions find a letter", finds.len());
    };
    // Or what lays out the text does, for a function that measures the box first.
    let mut seeks = Vec::new();
    for f in (inputs.iter().filter(|calls| calls.contains(&find))).flatten() {
        let calls = image.pieces(*f)?;
        for f in calls.iter().filter(|i| i.is_call_near()).map(target) {
            let code = image.pieces(f)?;
            let own = |at| {
                let own = |i: &Instruction| i.code() == Code::Lea_r64_m;
                (code.iter()).any(|i| own(i) && i.memory_displacement32() == at)
            };
            let asks =
                |i: &Instruction| i.is_call_near_indirect() && i.memory_displacement32() == 0x10;
            if !seeks.contains(&f) && own(measure) && own(layout) && code.iter().any(asks) {
                seeks.push(f);
            }
        }
    }
    let [seek] = seeks[..] else {
        bail!("{} functions ask for a letter", seeks.len());
    };

    let ask = image.lea_into(image.user("GetFocusedTextBox")?, Register::RAX)?;
    for f in image.calls(ask)? {
        let [tracker, state] = image.calls(f)?[..] else {
            continue;
        };
        let fields: Vec<_> = (image.whole(f)?.iter())
            .filter(|i| i.code() == Code::Mov_r64_rm64 && i.memory_base() == Register::RCX)
            .map(|i| i.memory_displacement32())
            .collect();
        let code = image.whole(state)?;
        let map = (code.iter())
            .find(|i| i.code() == Code::Lea_r64_m && i.memory_base() == Register::RCX)
            .map(|i| i.memory_displacement32());
        let (Some(&box_at), Some(&count), Some(map)) =
            (fields.iter().min(), fields.iter().max(), map)
        else {
            continue;
        };
        ensure!(
            count == box_at + 8 && code.iter().any(|i| field(i, Mnemonic::Mov, 0x40)),
            "the box with the cursor is kept differently"
        );
        let mut steps = vec![there, get];
        if let Some(set) = set {
            steps.extend(set);
        }
        steps.extend([
            part(0)?,
            tracker,
            step,
            find,
            lines,
            shift,
            seek,
            prologue(image, find)?.into(),
            prologue(image, seek)?.into(),
            takes,
            map,
            box_at,
        ]);
        return Ok((steps, measure, indices));
    }
    bail!("nothing knows the box with the cursor")
}

/// A label, a button and a box measure their text in the same way, in the second method of a part of
/// each. A BillboardGui marks the canvas while it draws its objects, and a text takes that over.
fn boards(image: &Image, selection: [u32; 10]) -> Result<[u32; 21]> {
    let [_, _, _, interface, _, _, enabled, ..] = selection;
    ensure!(interface != 0, "an object's interface is unknown");
    let method = |slot| anyhow::Ok(image.pe.derva::<u64>(slot)?.wrapping_sub(image.base) as u32);
    let field = |i: &Instruction, kind: Mnemonic, at: u32| {
        i.mnemonic() == kind && i.memory_base() != Register::None && i.memory_displacement32() == at
    };
    let mut asks = Vec::new();
    for (kind, from) in [
        ("TextLabel", "GuiLabel"),
        ("GuiTextButton", "GuiButton"),
        ("TextBox", "GuiObject"),
    ] {
        let name = format!(
            ".?AV?$GuiTextMixin@V{kind}@RBX@@V?$DescribedCreatable@V{kind}@RBX@@V{from}@2@@2@@RBX@@"
        );
        let mut found = Vec::new();
        for (at, table) in image.vftables(image.text(&name)? - 16)? {
            let Some(f) = (method(table + 8).ok()).filter(|&f| image.is_code(f)) else {
                continue;
            };
            let code = image.whole(f)?;
            let Some(call) = code.iter().position(|i| i.is_call_near()) else {
                continue;
            };
            let layout = code[..call].iter().any(|i| {
                i.mnemonic() == Mnemonic::Add
                    && i.op0_register() == Register::RCX
                    && i.op1_kind() == OpKind::Immediate8to64
                    && i.immediate8to64() == 0x50
            });
            let size = code[call].near_branch_target() as u32;
            let scales = |i: &Instruction| field(i, Mnemonic::Cmp, 0x32e);
            if layout && image.whole(size)?.iter().any(scales) {
                found.push((code[call].ip32(), size, at));
            }
        }
        let [found] = found[..] else {
            bail!("{} parts of a {kind} measure its text", found.len());
        };
        asks.push(found);
    }
    ensure!(
        asks.iter().all(|a| a.1 == asks[0].1),
        "texts are measured differently"
    );

    let parts = image.vftables(image.text(".?AVBillboardGui@RBX@@")? - 16)?;
    let part = |at| {
        let part = parts.iter().find(|p| p.0 == at);
        part.map(|p| p.1).context("a BillboardGui has other parts")
    };
    let drawn = 0xb8;
    let code = image.whole(method(part(drawn)? + 7 * 8)?)?;
    let marks = |i: &Instruction| i.code() == Code::Mov_rm8_imm8 && i.immediate8() == 1;
    ensure!(
        code.iter()
            .any(|i| marks(i) && i.memory_displacement32() == 0x19),
        "a billboard does not mark its canvas"
    );
    let needs = |kind| {
        let asks = move |i: &&Instruction| i.code() == kind && i.immediate8() == 0;
        let own = |i: &Instruction| i.memory_displacement32() + drawn;
        code.iter().filter(asks).map(own)
    };
    let mut on = needs(Code::Cmp_rm8_imm8);
    ensure!(
        on.next() == Some(enabled),
        "a billboard is drawn when it is off"
    );
    let shown = on.next().context("a billboard is always in the view")?;
    let hidden = (needs(Code::Cmp_rm64_imm8).next()).context("a billboard is always drawn")?;
    // Its place has the services, and one of them the player at this computer. It keeps the player
    // that it hides from weakly.
    let services = code
        .iter()
        .position(|i| {
            i.code() == Code::Lea_r64_m
                && i.op0_register() == Register::RCX
                && i.memory_base() == Register::RAX
        })
        .context("a billboard hides from nobody")?;
    let near = |i: &&Instruction| i.is_call_near();
    let to = |i: &Instruction| i.near_branch_target() as u32;
    let place = code[..services].iter().rfind(near).map(to);
    let player = code[services..].iter().find(near).map(to);
    let (Some(place), Some(player)) = (place, player) else {
        bail!("a billboard finds no player");
    };
    let own = code
        .iter()
        .find(|i| i.code() == Code::Cmp_rm8_imm8)
        .unwrap();
    let hides = code[services..]
        .iter()
        .find(|i| i.code() == Code::Mov_r64_rm64 && i.memory_base() == own.memory_base())
        .context("a billboard compares no player")?;
    let hides = hides.memory_displacement32() + drawn - 8;
    let players = code[services].memory_displacement32();
    let visible = (image.users("isCurrentlyVisible")?.into_iter())
        .filter_map(|f| image.calls(f).ok())
        .find(|calls| calls.get(1) == Some(&interface))
        .context("nothing tells if an object is visible")?[0];

    // It draws each of its objects that its room shows. Once a script has asked what is at a point it
    // has a tree of them, and draws those that the tree found: 24 bytes for each behind the first two
    // words of the tree's first word, their address and how many there are.
    let tree = image.whole(image.user("initializeQuadTree")?)?;
    let tree = (tree.iter().find(|i| i.code() == Code::Cmp_rm64_imm8))
        .context("a billboard always makes its tree")?
        .memory_displacement32();
    let mut trees = false;
    let mut rooms = Vec::new();
    for step in image.calls(method(part(drawn)? + 6 * 8)?)? {
        let code = image.whole(step)?;
        let has = (code.iter())
            .position(|i| i.code() == Code::Mov_r64_rm64 && field(i, Mnemonic::Mov, tree));
        trees |= has.is_some_and(|has| {
            let mut lea = code[has..].iter().filter(|i| i.code() == Code::Lea_r64_m);
            lea.any(|i| i.memory_index_scale() == 2)
                && lea.next().is_some_and(|i| i.memory_index_scale() == 8)
        });
        let to = |n: usize| {
            let i = &code[n];
            i.is_call_near_indirect().then(|| i.memory_displacement32())
        };
        let gives = |n: usize| {
            let room = code[n.saturating_sub(3)..n]
                .iter()
                .rfind(|i| i.code() == Code::Lea_r64_m && i.op0_register() == Register::RDX);
            room.map(|i| (i.memory_base(), i.memory_displacement32()))
        };
        for shows in (0..code.len()).filter(|&n| to(n) == Some(4 * 8) && gives(n).is_some()) {
            let had = (0..shows).rfind(|&n| to(n).is_some() && gives(n) == gives(shows));
            let Some(way) = had.and_then(to) else {
                continue;
            };
            let code = image.pieces(method(part(0)? + way)?)?;
            let room = code.first().context("no room")?;
            ensure!(
                room.code() == Code::Movups_xmm_xmmm128,
                "a billboard's room is made each time"
            );
            rooms.push(room.memory_displacement32());
        }
    }
    rooms.dedup();
    let [room] = rooms[..] else {
        bail!("{} rooms of a billboard", rooms.len());
    };
    ensure!(trees, "a billboard does not draw what its tree found");

    // What a label, too, has drawn takes the mark over.
    let labels = image.vftables(image.text(".?AVTextLabel@RBX@@")? - 16)?;
    let label = (labels.iter().find(|p| p.0 == drawn)).context("a label has other parts")?;
    let mut takes = false;
    for step in image.calls(method(label.1 + 6 * 8)?)? {
        // The walk can continue in a second unwind range.
        for i in image.pieces_in(step, 0x1400)? {
            if !i.is_call_near() && !i.is_jmp_short_or_near() {
                continue;
            }
            let code = image.pieces(i.near_branch_target() as u32)?;
            let sets = |at| code.iter().any(|i| field(i, Mnemonic::Mov, at));
            takes |= code.len() < 8 && sets(0x327) && sets(0x333);
        }
    }
    ensure!(takes, "a text does not take the mark of its canvas");
    let [a, b, c] = asks[..] else { unreachable!() };
    Ok([
        a.0,
        b.0,
        c.0,
        interface,
        part(0)?,
        visible,
        place,
        player,
        enabled,
        shown,
        hidden,
        room,
        players,
        hides,
        a.2,
        b.2,
        c.2,
        tree,
        image.class(".?AVTextLabel@RBX@@")?,
        image.class(".?AVGuiTextButton@RBX@@")?,
        image.class(".?AVTextBox@RBX@@")?,
    ])
}

/// A Workspace goes through what its world has to draw. A SurfaceGui there asks the canvas if its part
/// is in the view and where the camera is, keeps if it was drawn, and then draws its objects. CoreGui,
/// StarterGui and each PlayerGui have such a list, too.
fn surfaces(image: &Image) -> Result<[u32; 20]> {
    let method = |slot| anyhow::Ok(image.pe.derva::<u64>(slot)?.wrapping_sub(image.base) as u32);
    let parts = |name| image.vftables(image.text(name)? - 16);
    let draws = 7 * 8;
    let all = image.user("[FLog::AdornRenderStats] Rendering 3D Adorn Items, %u items")?;
    // The compiler has cut these functions into pieces.
    let whole = |f| image.pieces_in(f, 0x800);
    let code = whole(all)?;
    ensure!(
        (code.iter()).any(|i| i.is_call_near_indirect() && i.memory_displacement32() == draws),
        "what is in the world is drawn differently"
    );
    let begins =
        |i: &&Instruction| i.code() == Code::Sub_r64_rm64 && i.op1_kind() == OpKind::Memory;
    let items = code.iter().find(begins).context("nothing in the world")?;
    let items = items.memory_displacement32();
    let table = image.pe.exception()?.image();
    let entry = |piece: &u32| {
        let i = (table.binary_search_by_key(piece, |r| r.BeginAddress)).ok()?;
        Some(crate::pe::function_entry(image.pe, &table[i]))
    };
    let by = image.callers(all)?;
    let (at, piece) = (parts(".?AVWorkspace@RBX@@")?.into_iter())
        .filter_map(|(at, table)| Some((at, method(table + draws).ok()?)))
        .find_map(|(at, step)| Some((at, by.iter().find(|p| entry(p) == Some(step))?)))
        .context("a Workspace draws nothing")?;
    let code = image.whole(*piece)?;
    let calls = |i: &Instruction| i.is_call_near() && i.near_branch_target() as u32 == all;
    let call = (code.iter().position(calls)).context("a Workspace jumps to what draws")?;
    let list = (code[..call].iter())
        .rfind(|i| i.op0_register() == Register::RCX)
        .filter(|i| i.code() == Code::Mov_r64_rm64 && i.op1_kind() == OpKind::Memory)
        .context("a Workspace has no list of what to draw")?;
    let list = list.memory_displacement32() + at;

    let step = entry(piece).unwrap();
    let mut holders = image.calling(all)?;
    holders.retain(|&f| f != step);
    let [one, other] = holders[..] else {
        bail!("{} kinds of what holds interfaces", holders.len());
    };
    let others = image.calling(other)?;
    let world = image.calling(one)?.into_iter().find(|f| others.contains(f));
    let world = image.pieces_in(world.context("nothing draws a world")?, 0x1000)?;
    let flag = |i: &Instruction, base| {
        matches!(i.code(), Code::Cmp_rm8_r8 | Code::Cmp_rm8_imm8) && i.memory_base() == base
    };
    let loads = |i: &&Instruction| i.code() == Code::Mov_r64_rm64 && i.op1_kind() == OpKind::Memory;
    let holder = |f| {
        let mut code = image.pieces_in(f, 0x100)?;
        code.truncate(
            code.iter()
                .position(|i| i.mnemonic() == Mnemonic::Ret)
                .unwrap_or(0),
        );
        let call = code
            .iter()
            .position(calls)
            .context("a holder draws something else")?;
        let list = code[..call]
            .iter()
            .rfind(|i| i.op0_register() == Register::RCX);
        let list = list.filter(loads).context("a holder has no list")?;
        let asks = code.iter().find(|i| flag(i, Register::RCX));
        anyhow::Ok((
            list.memory_displacement32(),
            asks.map(|i| i.memory_displacement32()),
        ))
    };
    let (starter, core, holds, develops) = match (holder(one)?, holder(other)?) {
        ((a, None), (b, Some(asks))) if a == b => (other, one, a, asks),
        ((a, Some(asks)), (b, None)) if a == b => (one, other, a, asks),
        _ => bail!("StarterGui is always drawn"),
    };
    let finds = |at: usize, n| {
        let mut before = world[..at].iter().rev().filter(|i| i.is_call_near());
        let call = before
            .nth(n)
            .context("a world is drawn without a service")?;
        anyhow::Ok(call.near_branch_target() as u32)
    };
    let draws_holder = |f| {
        let at =
            (world.iter()).position(|i| i.is_call_near() && i.near_branch_target() as u32 == f);
        finds(at.context("a holder is not drawn")?, 0)
    };
    let mut flags = (0..world.len()).filter(|&i| flag(&world[i], Register::RAX));
    let (only, shown) = flags
        .next()
        .zip(flags.next())
        .context("interfaces are never hidden")?;
    let service = finds(only, 0)?;
    ensure!(finds(shown, 0)? == service, "two services hide interfaces");
    let edits = (world[shown..].windows(2))
        .position(|w| w[0].is_call_near() && w[1].code() == Code::Test_rm8_r8)
        .context("the player at this computer never edits")?;
    let edits = shown + edits;
    let local = world[..edits].iter().rfind(loads).context("no player")?;
    let children = world[edits..]
        .iter()
        .find(loads)
        .context("a player has no children")?;
    let holders = [
        service,
        world[only].memory_displacement32(),
        world[shown].memory_displacement32(),
        finds(shown, 1)?,
        local.memory_displacement32(),
        world[edits].near_branch_target() as u32,
        children.memory_displacement32(),
        image.class(".?AVPlayerGui@RBX@@")?,
        draws_holder(starter)?,
        develops,
        draws_holder(core)?,
        holds,
    ];

    let surface = parts(".?AVSurfaceGui@RBX@@")?;
    let surface = surface.iter().find(|p| p.0 == 0xb8);
    let surface = surface.context("a SurfaceGui has other parts")?.1;
    let (draw, walk) = (method(surface + draws)?, method(surface + 6 * 8)?);
    let code = whole(draw)?;
    let mut near = code.iter().filter(|i| i.is_call_near());
    let looks = near.next().context("a SurfaceGui is always drawn")?;
    let camera = (code.iter())
        .position(|i| i.is_call_near_indirect() && i.memory_displacement32() == 0)
        .context("a SurfaceGui asks for no camera")?;
    let place = code[camera..].iter().find(|i| i.is_call_near());
    let place = place.context("a camera has no place")?.near_branch_target() as u32;
    let code = whole(looks.near_branch_target() as u32)?;
    let (asks, call) = code
        .iter()
        .enumerate()
        .find(|(_, i)| i.code() == Code::Call_rm64)
        .context("a SurfaceGui does not ask if it is seen")?;
    let seen = if call.op0_kind() == OpKind::Memory {
        // A direct call through the table, instead of loading the method first.
        ensure!(
            call.memory_displacement32() != 0 && !call.is_ip_rel_memory_operand(),
            "no visibility method"
        );
        call
    } else {
        (code[..asks]
            .iter()
            .rfind(|i| i.op0_register() == call.op0_register()))
        .filter(|i| i.code() == Code::Mov_r64_rm64 && i.op1_kind() == OpKind::Memory)
        .context("a SurfaceGui asks something else")?
    };
    let seen = seen.memory_displacement32() / 8;

    // One function gives the projection of the view, for the one that projects points.
    let size = |f| {
        let code = whole(f)?;
        let half = |i: &&Instruction| i.code() == Code::Movsx_r32_rm16;
        let at: Vec<_> = (code.iter().filter(half).map(|i| i.memory_displacement32())).collect();
        anyhow::Ok(at.iter().copied().find(|x| at.contains(&(x + 2))))
    };
    let mut users = image.calling(place)?;
    users.sort_unstable();
    users.dedup();
    let mut found = Vec::new();
    for &f in &users {
        let Some(size_of) = size(f)? else {
            continue;
        };
        for by in image.calling(f)? {
            if users.contains(&by) && size(by)? == Some(size_of) {
                found.push(f);
            }
        }
    }
    found.dedup();
    let [project] = found[..] else {
        bail!("{} functions project the view", found.len());
    };
    let walks = prologue(image, walk)?.into();
    let board = parts(".?AVBillboardGui@RBX@@")?;
    let board = board.iter().find(|p| p.0 == 0xb8);
    let board = board.context("a BillboardGui has other parts")?.1;
    let mut all = [0; 20];
    all[..7].copy_from_slice(&[list, items, surface, walk, walks, project, seen]);
    all[7..19].copy_from_slice(&holders);
    all[19] = board;
    Ok(all)
}

/// The handler of an error with a character's texture calls Studio's own end:
/// `end(OutOfMemoryGraphics, text)`.
fn looks_refused(image: &Image) -> Result<u32> {
    let handler = image.user("Failed to allocate %d kB VRAM for humanoid texture: %s")?;
    let code = image.whole(handler)?;
    let end = code
        .windows(2)
        .find(|w| {
            w[0].code() == Code::Mov_r32_imm32
                && w[0].op0_register() == Register::ECX
                && w[0].immediate32() == 2
                && w[1].code() == Code::Call_rel32_64
        })
        .context("it does not end Studio")?;
    Ok(end[1].ip() as u32)
}

/// The method of Studio's RenderErrorModel that puts "Failed to Bind to Workspace" over the window.
fn bind_refused(image: &Image) -> Result<u32> {
    let model = image.class(".?AVRenderErrorModel@Studio@RBX@@")?;
    let tell = image.user("Studio.App.RenderScheduler.FailedToBindToWorkspace")?;
    (0..8)
        .map(|n| model + n * 8)
        .find(|&slot| {
            (image.pe.derva::<u64>(slot)).is_ok_and(|&f| f == image.base + u64::from(tell))
        })
        .context("no method of the model of render errors")
}

/// DeviceD3D11 keeps GetAdapter's reference and the result of querying
/// IDXGIAdapter3. Supply the two fields only if its destructor skips both.
fn unreleased_adapters(image: &Image) -> Result<[u32; 2]> {
    let table = image.class(".?AVDeviceD3D11@Graphics@RBX@@")?;
    // The receiver in rcx is the adapter. The next field gets the interface
    // (or null on failure), just before the next query on the same adapter.
    const ADAPTER3: [u8; 16] = 0xfd93_3ece_5380_98a7_4310_1392_6459_67a4_u128.to_le_bytes();
    let at = image
        .users_of(table)?
        .into_iter()
        .find_map(|function| {
            let code = image.whole(function).ok()?;
            let mut windows = code.windows(6);
            let query = windows.find(|w| {
                w[0].code() == Code::Mov_r64_rm64
                    && w[0].op0_register() == Register::RCX
                    && w[2].memory_base() == Register::RCX
                    && w[4].mnemonic() == Mnemonic::Lea
                    && w[4].is_ip_rel_memory_operand()
                    && w[4].op0_register() == Register::RDX
                    && image
                        .pe
                        .derva_slice::<u8>(w[4].ip_rel_memory_address() as u32, 16)
                        .is_ok_and(|id| id == ADAPTER3)
                    && w[5].code() == Code::Call_rm64
                    && w[5].memory_base() == w[2].op0_register()
                    && w[5].memory_displacement32() == 0
            })?;
            let base = query[0].memory_base();
            let at = query[0].memory_displacement32();
            windows
                .any(|w| {
                    w[0].code() == Code::Mov_rm64_r64
                        && w[0].memory_base() == base
                        && w[0].memory_displacement32() == at + 8
                        && w[1].code() == Code::Mov_r64_rm64
                        && w[1].op0_register() == Register::RCX
                        && w[1].memory_base() == base
                        && w[1].memory_displacement32() == at
                })
                .then_some(at)
        })
        .filter(|&at| at >= 24 && at.is_multiple_of(8))
        .context("no adjacent adapter and IDXGIAdapter3 fields")?;

    // The deleting destructor calls the destructor which releases and
    // clears the three preceding pointers (factory, device and context).
    let deleting = (*image.pe.derva::<u64>(table)? - image.base) as u32;
    let destroy = image.whole(image.nth_call(deleting, 0)?)?;
    let releases = |offset| {
        destroy.windows(3).any(|w| {
            w[2].code() == Code::Mov_rm64_r64
                && w[2].memory_displacement32() == offset
                && w[..2]
                    .iter()
                    .any(|i| i.code() == Code::Call_rm64 && i.memory_displacement32() == 16)
        })
    };
    ensure!(
        releases(at - 24)
            && releases(at - 16)
            && releases(at - 8)
            && !destroy.iter().any(|i| i.memory_base() != Register::RSP
                && [at, at + 8].contains(&i.memory_displacement32())),
        "different adapter ownership"
    );
    Ok([table, at])
}

// Match the entire function except for the given four-byte linker displacements.
fn exact_body<const N: usize>(image: &Image, digest: &str, relative: &[usize]) -> Option<u32> {
    let table = image.pe.exception().ok()?.image();
    table.iter().find_map(|f| {
        let at = f.BeginAddress;
        if f.EndAddress.checked_sub(at)? as usize != N {
            return None;
        }
        let bytes = image.pe.derva_slice::<u8>(at, N).ok()?;
        let mut code: [u8; N] = bytes.try_into().ok()?;
        for &i in relative {
            code[i..i + 4].fill(0);
        }
        (crate::sha256(&code) == digest).then_some(at)
    })
}

/// The global and per-thread paths both end in a tail call passing zero
/// as the time. Recheck that, as well as the conversion, on each build.
fn allocation_time(image: &Image) -> Result<[u32; 2]> {
    use Register::{R8, RCX, XMM0};
    let round = image.import_slot("api-ms-win-crt-math-l1-1-0.dll", "llround")?;
    let table = image.pe.exception()?.image();
    let owner = |ip| {
        table
            .get(table.partition_point(|f| f.EndAddress <= ip))
            .filter(|f| f.BeginAddress <= ip)
            .map(|f| f.BeginAddress)
            .context("no allocation counter")
    };
    // Two mulsd xmm0,xmm1 followed by an imported call.
    let pattern = AhoCorasick::new([b"\xf2\x0f\x59\xc1\xf2\x0f\x59\xc1\xff\x15"])?;
    let mut sites = [None; 2];
    for (lo, bytes) in crate::pe::code(image.pe) {
        for m in pattern.find_iter(bytes) {
            if m.end() + 4 > bytes.len() || crate::pe::rel(bytes, m.start(), lo, 14) != round {
                continue;
            }
            let site = lo + m.start() as u32;
            let f = owner(site)?;
            let body = image.whole(f)?;
            let Some([load, inc, _, mul, _, first]) = body.get(4..10) else {
                continue;
            };
            if load.code() != Code::Movq_xmm_rm64
                || load.op1_register() != R8
                || load.op0_register() != XMM0
                || inc.code() != Code::Inc_rm32
                || inc.memory_base() != RCX
                || !matches!(inc.memory_displacement32(), 0 | 4)
                || mul.mnemonic() != Mnemonic::Mulsd
                || first.ip32() != site
            {
                continue;
            }
            let jumps = image.scan(&[f], Mnemonic::Jmp)?.remove(0);
            ensure!(
                jumps.len() == 2
                    && image.callers(f)?.is_empty()
                    && image.users_of(f)?.is_empty()
                    && image.ro_pointer_slots_many(&[f])[0].is_empty(),
                "different allocation counter callers"
            );
            let code = image.whole(owner(jumps[0])?)?;
            let zero = |w: &[Instruction]| {
                w[0].mnemonic() == Mnemonic::Xorps
                    && w[0].op0_register() == XMM0
                    && w[0].op1_register() == XMM0
                    && matches!(w[1].mnemonic(), Mnemonic::Mov | Mnemonic::Lea)
                    && w[2].code() == Code::Movq_rm64_xmm
                    && w[2].op0_register() == R8
                    && w[2].op1_register() == XMM0
                    && w[3..]
                        .iter()
                        .all(|i| matches!(i.op0_register(), Register::RSP | Register::RBX | RCX))
            };
            ensure!(
                code.len() == 19
                    && code[4].mnemonic() == Mnemonic::Je
                    && code[4].near_branch_target() == code[13].ip()
                    && code[5].is_call_near()
                    && [code[12].ip32(), code[18].ip32()] == jumps[..]
                    && zero(&code[6..12])
                    && zero(&code[13..18]),
                "nonzero allocation duration"
            );
            let index = (inc.memory_displacement32() / 4) as usize;
            ensure!(
                sites[index].replace(site).is_none(),
                "multiple allocation counters"
            );
        }
    }
    let [Some(a), Some(b)] = sites else {
        bail!("missing allocation counters")
    };
    Ok([a, b])
}

fn render_key(image: &Image) -> Option<u32> {
    // Both halves of the geometry key's initial value, interleaved with
    // the two input loads. The stack check and the multiply can vary.
    const HIGH: u64 = 0xcf47_0aac_6cb2_93d2;
    const LOW: u64 = 0xf52f_88bf_3230_7f8f;
    let find = AhoCorasick::new([LOW.to_le_bytes()]).ok()?;
    let table = image.pe.exception().ok()?.image();
    let mut hit = None;
    for (lo, bytes) in crate::pe::code(image.pe) {
        for m in find.find_iter(bytes) {
            let ip = lo + m.start() as u32;
            let Some(f) = table.get(table.partition_point(|f| f.EndAddress <= ip)) else {
                continue;
            };
            if f.BeginAddress <= ip
                && f.EndAddress - f.BeginAddress < 512
                && geometry_loop(&image.whole(f.BeginAddress).ok()?, HIGH, LOW)
                && hit.replace(f.BeginAddress).is_some()
            {
                return None;
            }
        }
    }
    hit
}

fn geometry_loop(code: &[Instruction], high: u64, low: u64) -> bool {
    use Mnemonic::*;
    let load = |i: &Instruction, d| {
        i.code() == Code::Mov_r64_rm64
            && i.memory_base() == Register::RCX
            && i.memory_displacement32() == d
    };
    let seed = |i: &Instruction, value| i.code() == Code::Mov_r64_imm64 && i.immediate64() == value;
    let Some(init) = code
        .windows(4)
        .find(|w| load(&w[0], 8) && seed(&w[1], high) && load(&w[2], 0) && seed(&w[3], low))
    else {
        return false;
    };
    // The product wraps at 128 bits. The compiler can multiply the low
    // words by 345 directly or from a stack slot shared with a vector path.
    let mut factors = code
        .iter()
        .filter(|i| matches!(i.code(), Code::Imul_r64_rm64_imm32 | Code::Mov_rm64_imm32));
    let (Some(a), Some(b), None) = (factors.next(), factors.next(), factors.next()) else {
        return false;
    };
    if a.immediate32() != 345
        || b.immediate32() != 345
        || b.code() != Code::Imul_r64_rm64_imm32
        || b.op1_register() != init[1].op0_register()
        || (a.code() == Code::Mov_rm64_imm32
            && (a.memory_base() != Register::RSP || !code.iter().any(|i| i.mnemonic() == Vpmullq)))
        || code.iter().filter(|i| i.mnemonic() == Call).count() != 1
        || !code
            .iter()
            .any(|i| i.code() == Code::Shl_rm64_imm8 && i.immediate8() == 24)
        || code
            .iter()
            .filter(|i| i.code() == Code::Shr_rm64_imm8 && i.immediate8() == 32)
            .count()
            != 8
    {
        return false;
    }
    // Consume the bytes of the second word first, then fold the result
    // to 64 and 32 bits. Check the loop counter and its back edge.
    let end = [
        Movzx, Xor, Shr, Mov, Shr, Shl, Or, Sub, Jne, Xor, Mov, Mov, Shr, Xor,
    ];
    code.windows(end.len()).any(|w| {
        w.iter().map(Instruction::mnemonic).eq(end)
            && w[0].op1_register().full_register() == init[0].op0_register()
            && w[2].op0_register() == init[0].op0_register()
            && w[2].immediate8() == 8
            && w[3].op1_register() == init[2].op0_register()
            && w[4].op0_register() == init[2].op0_register()
            && w[4].immediate8() == 8
            && w[5].immediate8() == 56
            && w[7].immediate8() == 1
            && w[8].near_branch_target() > init[3].ip()
            && w[8].near_branch_target() < b.ip()
            && b.ip() < w[0].ip()
            && code.iter().any(|i| {
                i.code() == Code::Mov_r32_imm32
                    && i.immediate32() == 16
                    && i.op0_register().full_register() == w[7].op0_register()
                    && i.ip() < w[8].near_branch_target()
            })
            && w[12].immediate8() == 32
            && w[13].op0_register() == Register::RAX
    })
}

fn terrain_cells(image: &Image) -> Option<[u32; 2]> {
    const INDEX: &[u8] = b"\x8b\xc2\x48\x6b\xc0\x44\x48\x03\xc1\xc3";
    const DIGEST: &str = "6caef8a591fe50f36d36ad0f76eb08bfbc118b0475306e69ac911ad8c5e01045";
    if let Some(at) = exact_body::<0x810>(
        image,
        DIGEST,
        &[
            0x3f, 0x6a, 0x298, 0x2ad, 0x2ba, 0x2d9, 0x3f5, 0x422, 0x6b9, 0x7e6,
        ],
    ) {
        // The second call returns table + 68 * index. The fourth maps a material.
        let calls = image.calls(at).ok()?;
        let index = image
            .pe
            .derva_slice::<u8>(*calls.get(1)?, INDEX.len())
            .ok()?;
        return (index == INDEX).then_some([at, *calls.get(3)?]);
    }

    let find = AhoCorasick::new([INDEX]).ok()?;
    let mut hit = None;
    for (lo, code) in crate::pe::code(image.pe) {
        for m in find.find_iter(code) {
            let index = lo + m.start() as u32;
            for f in image.callers(index).ok()? {
                if let Some(grass) = grass_grid(image, f, index)
                    && hit.replace([f, grass]).is_some()
                {
                    return None;
                }
            }
        }
    }
    hit
}

// On the indexed, non-water path Studio reads width, height, depth, pitch
// and data from argument six. The branch at options + 40 enters that path.
fn grass_grid(image: &Image, at: u32, index: u32) -> Option<u32> {
    let body = image.whole(at).ok()?;
    let head = body.get(..15)?;
    let field = |i: &Instruction, r, d| i.memory_base() == r && i.memory_displacement32() == d;
    let stack = |i: &Instruction, d| field(i, Register::RSP, d);
    let options = head.iter().find(|i| stack(i, 224))?.op0_register();
    if prologue(image, at).ok()? != 15
        || head[9].code() != Code::Sub_rm64_imm32
        || head[9].op0_register() != Register::RSP
        || head[9].immediate32() != 128
        || head[4..9].iter().any(|i| i.mnemonic() != Mnemonic::Push)
        || head[13].code() != Code::Cmp_rm32_imm8
        || !field(&head[13], options, 40)
        || head[13].immediate8() != 0
        || head[14].mnemonic() != Mnemonic::Je
    {
        return None;
    }
    let path = &body[body
        .iter()
        .position(|i| i.ip() == head[14].near_branch_target())?..];
    let call = path
        .iter()
        .position(|i| i.is_call_near() && i.near_branch_target() == index as u64)?;
    let before = &path[..call];
    let after = &path[call + 1..];
    let [load, _, water, ..] = before else {
        return None;
    };
    let grid = load.op0_register();
    let byte = |d| {
        before.iter().find(|i| {
            i.code() == Code::Movzx_r32_rm8
                && i.memory_index_scale() == 4
                && i.memory_displacement32() == d
        })
    };
    let first = byte(0)?;
    if load.code() != Code::Mov_r64_rm64
        || !stack(load, 216)
        || water.code() != Code::Movzx_r32_rm8
        || !stack(water, 232)
        || !grid.is_gpr64()
        || ![0, 4, 8, 12, 16]
            .into_iter()
            .all(|d| before.iter().any(|i| field(i, grid, d)))
        || ![byte(1)?, byte(2)?].iter().all(|i| {
            i.memory_base() == first.memory_base() && i.memory_index() == first.memory_index()
        })
        || !before
            .iter()
            .any(|i| i.mnemonic() == Mnemonic::Lea && field(i, Register::RCX, 2))
        || !before.iter().rev().take(6).any(|i| {
            i.code() == Code::Mov_r64_rm64
                && i.op0_register() == Register::RCX
                && field(i, options, 16)
        })
        || !after
            .iter()
            .take(3)
            .any(|i| i.code() == Code::Mov_r32_rm32 && field(i, Register::RAX, 4))
    {
        return None;
    }

    // Exactly three bytes in each eight-byte output, and exactly three flags.
    let out = after
        .iter()
        .position(|i| i.code() == Code::Add_rm64_imm8 && i.immediate8() == 8)?;
    let dst = after[out].op0_register();
    let after = &after[..out];
    let stores = after.get(out.checked_sub(4)?..)?;
    let flags = &path[call.checked_sub(10)?..call + 1 + out];
    if !after
        .iter()
        .any(|i| i.code() == Code::Cmp_rm8_r8 && field(i, options, 48))
        || ![-2, -1, 0].into_iter().all(|d| {
            stores
                .iter()
                .any(|i| i.code() == Code::Mov_rm8_r8 && field(i, dst, d as u32))
        })
        || ![1, 2, 4].iter().all(|&bit| {
            flags.iter().any(|i| {
                i.mnemonic() == Mnemonic::Or
                    && i.op1_kind() == OpKind::Immediate8
                    && i.immediate8() == bit
            })
        })
    {
        return None;
    }
    let grass = after.iter().find(|i| {
        i.code() == Code::Cmp_rm32_imm32 && i.immediate32() == 0x500 && i.memory_index_scale() == 4
    })?;
    let table = after.iter().find(|i| {
        i.mnemonic() == Mnemonic::Lea
            && i.is_ip_rel_memory_operand()
            && i.op0_register() == grass.memory_base()
    })?;
    if !after.iter().any(|i| {
        i.code() == Code::Cmp_rm64_imm8
            && i.op0_register() == grass.memory_index()
            && i.immediate8() == 23
    }) {
        return None;
    }
    let materials = image
        .pe
        .derva_slice::<u32>(table.ip_rel_memory_address() as u32, 23)
        .ok()?;
    materials
        .iter()
        .position(|&id| id == 0x500)
        .filter(|&p| p != 0) // Zero means unresolved to the manifest reader.
        .map(|p| p as u32)
}

fn terrain_row(image: &Image) -> Option<(u32, Option<[u8; 2]>)> {
    let decoder = image
        .user("Error while decoding data: chunk overflow at %u cells")
        .ok()?;
    let mut rows = Vec::new();
    for f in image.users("Voxel/unpacked_chunks").ok()? {
        let calls = image.calls(f).ok()?;
        for pair in calls.windows(2).filter(|w| w[0] == decoder) {
            let body = image.whole(pair[1]).ok()?;
            if let Some(row) = row_loop(image, &body) {
                rows.push(row);
            }
        }
    }
    let [row] = rows[..] else { return None };
    Some(row)
}

// From loading the material through all three loops (prefix, cells, suffix).
// Keep every register and operand. Ignore alignment and stack slot numbers,
// and identify a branch by its condition and destination instruction.
fn row_loop(image: &Image, body: &[Instruction]) -> Option<(u32, Option<[u8; 2]>)> {
    const DIGEST: &str = "2497e41d959f33916f9b8bc699a9f09961aa41c0521b046d893882dca57b64cb";
    let ops: Vec<_> = body
        .iter()
        .filter(|i| i.mnemonic() != Mnemonic::Nop)
        .collect();
    let row = ops.windows(57).find(|w| {
        w[0].code() == Code::Movzx_r32_rm8
            && w[0].op0_register() == Register::EBX
            && w[0].memory_base() == Register::RDI
    })?;
    let mixed = row[31].near_branch_target();
    let mut code = Vec::new();
    for i in &row[..54] {
        let bytes = image.pe.derva_slice::<u8>(i.ip32(), i.len()).ok()?;
        if i.is_jcc_short_or_near() {
            let target = i.near_branch_target();
            let dest = if target == mixed {
                u8::MAX
            } else {
                row.iter().position(|op| op.ip() == target)? as u8
            };
            code.extend([bytes[usize::from(bytes[0] == 0x0f)] & 15, dest]);
        } else {
            let start = code.len();
            code.extend_from_slice(bytes);
            if i.memory_base() == Register::RSP {
                *code.get_mut(start + 3)? = 0;
            }
        }
    }
    if crate::sha256(&code) != DIGEST {
        return None;
    }
    // Both exits restore the same grid and call the same writer.
    let m = ops.iter().position(|i| i.ip() == mixed)?;
    let exit = ops.get(m..m + 3)?;
    if !row[56].is_call_near()
        || !exit[2].is_call_near()
        || row[56].near_branch_target() != exit[2].near_branch_target()
        || row[54..56] != exit[..2]
    {
        return None;
    }
    let at = row[29].next_ip32();
    let end = row[40].ip32();
    if body.iter().any(|i| {
        (i.ip32() < at || i.ip32() >= end)
            && i.op0_kind() == OpKind::NearBranch64
            && (at..end).contains(&(i.near_branch_target() as u32))
    }) {
        return None;
    }
    let jump = |to: u32, after| {
        u8::try_from(to.checked_sub(at + after)?)
            .ok()
            .filter(|&n| n <= 127)
    };
    let exits = [jump(mixed as u32, 33)?, jump(end, 35)?];
    Some((at, (exits != [0x6a, 0]).then_some(exits)))
}

/// The first call prices a change, the second requests it. Both need
/// the same selector and the estimate must read the packed boundaries.
fn mip_levels(image: &Image) -> Result<[u32; 2]> {
    let owner =
        image.user("[FLog::ContentResidency] Skip: getChangeInBytes is zero (ItemPtr: 0x%p)")?;
    let price = image.nth_call(owner, 0)?;
    let level = image.nth_call(price, 0)?;
    let cost = image.only_call(price, level)?;
    let texture = image.whole(level)?;
    let field = |i: &Instruction, offset| {
        i.memory_base() == Register::RCX && i.memory_displacement32() == offset
    };
    ensure!(
        texture
            .iter()
            .any(|i| field(i, 0x180) && i.code() == Code::Cmp_rm8_imm8 && i.immediate8() == 1)
            && texture
                .iter()
                .any(|i| field(i, 0x184) && i.code() == Code::Movzx_r32_rm8)
            && image.whole(price)?.windows(3).any(|w| {
                w[0].code() == Code::Mov_r32_rm32
                    && w[0].memory_base() == Register::RBX
                    && w[0].memory_displacement32() == 0x78
                    && w[0].op0_register() == Register::EDX
                    && w[1].mnemonic() == Mnemonic::Shr
                    && w[1].op0_register() == Register::EDX
                    && w[2].mnemonic() == Mnemonic::And
                    && w[2].op0_register() == Register::DL
                    && w[2].immediate8() == 15
            }),
        "different packed texture layout"
    );
    let code = image.whole(owner)?;
    let mut requests = code.windows(4).filter(|w| {
        w[0].code() == Code::Mov_r32_imm32
            && w[0].op0_register() == Register::EDX
            && w[0].immediate32() == u32::MAX
            && w[1].is_call_near()
            && w[1].near_branch_target() == u64::from(level)
            && w[3].op1_register() == Register::AL
            && w[3].op0_register() == Register::R8D
    });
    let load = requests.next().context("missing texture request")?[1].ip32();
    ensure!(requests.next().is_none(), "ambiguous texture request");
    Ok([cost, load])
}

fn join_tasks(image: &Image) -> Result<u32> {
    let sender =
        image.user("[DFLog::ReplicationDataCaching] Shuffling instances before serializing.")?;
    // Divide the snapshot by min(instance count, max(1, workers())).
    let code = image.whole(sender)?;
    let mut tasks = code.windows(9).filter(|w| {
        w[0].is_call_near()
            && w[1].code() == Code::Mov_r32_imm32
            && w[1].immediate32() == 1
            && w[1].op0_register() == Register::ECX
            && w[2].mnemonic() == Mnemonic::Cmp
            && w[2].op0_register() == Register::RAX
            && w[2].op1_register() == Register::RCX
            && w[3].mnemonic() == Mnemonic::Cmova
            && w[3].op0_register() == Register::ECX
            && w[3].op1_register() == Register::EAX
            && w[4].mnemonic() == Mnemonic::Cmp
            && w[4].op1_register() == Register::ECX
            && w[5].mnemonic() == Mnemonic::Cmovl
            && w[5].op0_register() == Register::ECX
            && w[5].op1_register() == w[4].op0_register()
            && w[6].mnemonic() == Mnemonic::Mov
            && w[6].op0_register() == Register::EAX
            && w[6].op1_register() == w[4].op0_register()
            && w[7].mnemonic() == Mnemonic::Cdq
            && w[8].mnemonic() == Mnemonic::Idiv
            && w[8].op0_register() == Register::ECX
    });
    let call = tasks.next().context("missing worker count")?[0].ip32();
    ensure!(tasks.next().is_none(), "ambiguous worker count");
    Ok(call)
}

/// See `Render::shared_strings`.
fn shared_strings(image: &Image) -> Result<[u32; 6]> {
    let is = |i: &Instruction, what, a, b| {
        i.mnemonic() == what && i.op0_register() == a && i.op1_register() == b
    };
    let called = |code: &[Instruction]| -> Vec<u32> {
        let calls = code.iter().filter(|i| i.is_call_near());
        calls.map(|i| i.near_branch_target() as u32).collect()
    };
    let reader = image.user(" << bpfString SharedString %zu/%zu")?;
    let mut makers = called(&image.whole(reader)?);
    makers.sort_unstable();
    makers.dedup();
    // It hands each text on with a kind. That takes one of two hashes, and then the string from the table.
    let mut found = Vec::new();
    for kind in makers {
        let Ok(code) = image.whole(kind) else {
            continue;
        };
        let [hash, find, ..] = called(&code)[..] else {
            continue;
        };
        let Ok(code) = image.whole(hash) else {
            continue;
        };
        let none = code.windows(4).find(|w| {
            is(&w[0], Mnemonic::Test, Register::R8D, Register::R8D)
                && w[1].mnemonic() == Mnemonic::Je
                && is(&w[2], Mnemonic::Cmp, Register::R8D, Register::None)
                && w[2].immediate(1) == 1
                && w[3].mnemonic() == Mnemonic::Jne
        });
        let Some(none) = none else { continue };
        let none = none[1].near_branch_target();
        let blake = code.iter().find(|i| i.ip() >= none && i.is_call_near());
        let blake = blake.context("no hash of the first kind")?;
        found.push((kind, hash, find, blake.near_branch_target() as u32));
    }
    let [(kind, hash, find, blake)] = found[..] else {
        bail!("shared strings with a kind: {found:x?}");
    };
    // What makes a string without a kind takes the first hash itself, or gives the
    // one for both a zero. What gives an owner another string lets go of one, too.
    let (mut plain, mut ready) = (Vec::new(), Vec::new());
    for f in image.calling(find)? {
        let code = image.whole(f)?;
        let calls = called(&code);
        let first = calls.starts_with(&[hash, find])
            && code
                .iter()
                .take_while(|i| !i.is_call_near())
                .any(|i| is(i, Mnemonic::Xor, Register::R8D, Register::R8D));
        if !first && !calls.contains(&blake) {
            continue;
        }
        let locked: Vec<_> = code.iter().filter(|i| i.has_lock_prefix()).collect();
        let callers = if !first && locked.is_empty() {
            image.callers(f)?
        } else {
            Vec::new()
        };
        match (&locked[..], &callers[..]) {
            // What makes the ready string can be apart from the one place that
            // puts it into its caller's room and counts one owner more.
            ([], &[wrapper]) => {
                let body = image.whole(wrapper)?;
                let add =
                    body.windows(4)
                        .find(|w| {
                            w[0].is_call_near()
                                && w[0].near_branch_target() == u64::from(f)
                                && w[1].code() == Code::Mov_r64_rm64
                                && w[1].memory_base() == Register::RAX
                                && w[2].code() == Code::Mov_rm64_r64
                                && w[2].memory_displacement32() == 0
                                && body.iter().take_while(|i| i.ip() < w[0].ip()).any(|i| {
                                    is(i, Mnemonic::Mov, w[2].memory_base(), Register::RCX)
                                })
                                && w[2].op1_register() == w[1].op0_register()
                                && w[3].has_lock_prefix()
                                && w[3].code() == Code::Inc_rm32
                                && w[3].memory_base() == w[1].op0_register()
                        })
                        .context("different ready string")?;
                ready.push([wrapper, add[3].memory_displacement32()]);
            }
            ([], _) => plain.push(f),
            ([add], _) if add.mnemonic() == Mnemonic::Inc && add.memory_size().size() == 4 => {
                ready.push([f, add.memory_displacement32()]);
            }
            _ => {}
        }
    }
    let ([plain], [[ready, owners]]) = (&plain[..], &ready[..]) else {
        bail!("shared strings without a kind: {plain:x?}, ready: {ready:x?}");
    };
    let first = |f| start(image, f, 5).map(u32::from);
    Ok([*ready, *owners, *plain, first(*plain)?, kind, first(kind)?])
}

fn terrain_queue(image: &Image) -> Result<[u32; 2]> {
    let name = image.text("ClusterPacketCacheTaskQueue")?;
    let mut sites = Vec::new();
    for owner in image.users_of(name)? {
        let ops = image.whole(owner)?;
        for (n, w) in ops.windows(12).enumerate() {
            if !w[0].is_ip_rel_memory_operand() || w[0].ip_rel_memory_address() != u64::from(name) {
                continue;
            }
            // The fifth argument is a local structure. Its budget at +8
            // was converted from milliseconds before constructing the name.
            let local = w[5].memory_displacement32();
            ensure!(
                w[5].code() == Code::Lea_r64_m
                    && w[5].memory_base() == Register::RBP
                    && w[6].code() == Code::Mov_rm64_r64
                    && w[6].memory_base() == Register::RSP
                    && w[6].memory_displacement32() == 32
                    && w[6].op1_register() == w[5].op0_register()
                    && w[7].op0_register() == Register::R9D
                    && w[7].try_immediate(1)? == 13
                    && w[8..11].iter().all(|i| i.code() == Code::Lea_r64_m)
                    && w[8..11].iter().map(Instruction::op0_register).eq([
                        Register::R8,
                        Register::RDX,
                        Register::RCX
                    ])
                    && w[11].is_call_near()
                    && ops[..n]
                        .windows(2)
                        .any(|s| s[0].mnemonic() == Mnemonic::Mulsd
                            && s[1].code() == Code::Movsd_xmmm64_xmm
                            && s[1].memory_base() == Register::RBP
                            && s[1].memory_displacement32() == local.wrapping_add(8)
                            && s[1].op1_register() == s[0].op0_register()),
                "different terrain queue options"
            );
            sites.push(w[11]);
        }
    }
    let [a, b] = sites[..] else {
        bail!("expected two terrain queue constructors")
    };
    ensure!(
        a.near_branch_target() == b.near_branch_target(),
        "different queue constructors"
    );
    Ok([a.ip32(), b.ip32()])
}

fn terrain_length(image: &Image) -> Result<u32> {
    let reader = image.user("Attempt to read past voxel stream bound when processing terrain.")?;
    let decoder = image.user("Error while decoding data: chunk overflow at %u cells")?;
    let mut found = None;
    // The box is local. The next call copies the input with the length
    // returned by the decoder. Only that length survives.
    for w in image.whole(reader)?.windows(17) {
        if w[0].code() != Code::Lea_r64_m
            || w[0].op0_register() != Register::RCX
            || w[0].memory_base() != Register::RBP
            || !w[1].is_call_near()
            || w[3].op0_register() != Register::R8D
            || w[4].op0_register() != Register::RDX
            || w[4].op1_kind() != OpKind::Register
            || w[5] != w[0]
            || !w[6].is_call_near()
            || w[7].op1_register() != Register::RAX
            || image.nth_call(w[6].near_branch_target() as u32, 0).ok() != Some(decoder)
        {
            continue;
        }
        if w[8..].windows(4).any(|s| {
            s[0].op0_register() == Register::R8
                && (s[0].op1_register() == w[7].op0_register()
                    || s[0].op1_register() == Register::RAX)
                && s[1] == w[4]
                && s[2].code() == Code::Lea_r64_m
                && s[2].op0_register() == Register::RCX
                && s[2].memory_base() == Register::RBP
                && s[2] != w[5]
                && s[3].is_call_near()
        }) {
            ensure!(
                found.replace(w[6].ip32()).is_none(),
                "multiple chunk measurements"
            );
        }
    }
    found.context("no chunk measurement")
}

// Both changes move instructions. Require the complete allocation routine
// and the complete row loop respectively, including the alignment padding.
fn terrain_grid(image: &Image) -> Option<u32> {
    let f = exact_body::<124>(
        image,
        "e8288ac19afba6a52465f60e2411d5437d58c451d53fc1daee7b2680a73e3507",
        &[15, 20, 33, 55, 108],
    )?;
    let calls = image.calls(f).ok()?;
    (calls.first()? == calls.get(2)?).then_some(f + 13)
}

fn terrain_write(image: &Image) -> Option<u32> {
    let f = exact_body::<366>(
        image,
        "c8b3281159fd9cde828bdc6d1f6213fb6c079e3e2242c36019d8e8a0d4958351",
        &[42, 362],
    )?;
    let lookup = image.nth_call(f, 0).ok()?;
    image
        .whole(lookup)
        .ok()?
        .iter()
        .take(4)
        .any(|i| {
            i.code() == Code::Mov_r32_rm32
                && i.memory_base() == Register::RCX
                && i.memory_displacement32() == 16
        })
        .then_some(f + 41)
}

fn terrain_run(image: &Image) -> Option<u32> {
    // Include the decoder's length checks and the separate short-run path.
    const DIGEST: &str = "f8f0531b2b4d86b3bc23dfe943730c14b898b9a4a407e2d5434782df4a56a671";
    let at = exact_body::<0x2b9>(
        image,
        DIGEST,
        &[0x8e, 0x10f, 0x231, 0x254, 0x299, 0x2a3, 0x2aa, 0x2b4],
    )?;
    Some(at + 0x167)
}

fn terrain_prefetch(image: &Image) -> Option<u32> {
    let code = image.whole(terrain_loader(image).ok()?).ok()?;
    // Atlas and quiet-frame branches both skip the usage check. Only the
    // latter is optional. Verify both edges to skip this layer as well.
    let zero = |i: &Instruction, op, field| {
        i.code() == op && i.memory_displacement32() == field && i.immediate8() == 0
    };
    let mut matches = code.windows(9).filter(|w| {
        let same_record = |a: &Instruction, b: &Instruction| {
            a.memory_base() == b.memory_base()
                && a.memory_index() == b.memory_index()
                && a.memory_index_scale() == b.memory_index_scale()
        };
        zero(&w[0], Code::Cmp_rm8_imm8, 44)
            && zero(&w[2], Code::Cmp_rm8_imm8, 48)
            && zero(&w[4], Code::Cmp_rm32_imm8, 232)
            && zero(&w[6], Code::Cmp_rm8_imm8, 60)
            && zero(&w[8], Code::Mov_rm8_imm8, 44)
            && same_record(&w[0], &w[6])
            && same_record(&w[0], &w[8])
            && same_record(&w[2], &w[4])
            && w[1].mnemonic() == Mnemonic::Je
            && w[7].mnemonic() == Mnemonic::Je
            && w[1].near_branch_target() == w[7].near_branch_target()
            && w[3].mnemonic() == Mnemonic::Jne
            && w[5].code() == Code::Jne_rel8_64
            && w[5].len() == 2
            && w[3].near_branch_target() == w[8].ip()
            && w[5].near_branch_target() == w[8].ip()
    });
    let at = matches.next()?[5].ip32();
    matches.next().is_none().then_some(at)
}

/// Reflections first ask whether the sky is ready. For a sky with an
/// atmosphere that is a test of the pending bits in the sky object.
fn sky(image: &Image, map: u32) -> Result<[u32; 2]> {
    let ready = image.nth_call(map, 0)?;
    let [mode, _, _, _, _, _, one, _, sky, flags, done, ..] = image.whole(ready)?[..] else {
        bail!("no sky test")
    };
    ensure!(
        mode.code() == Code::Mov_r32_rm32
            && mode.memory_base() == Register::RCX
            && one.code() == Code::Cmp_rm32_imm8
            && one.op0_register() == mode.op0_register()
            && one.immediate8() == 1
            && sky.code() == Code::Mov_r64_rm64
            && sky.memory_base() == Register::RCX
            && flags.code() == Code::Cmp_rm32_imm8
            && flags.memory_base() == sky.op0_register()
            && flags.memory_displacement32() == 8
            && flags.immediate8() == 0
            && done.mnemonic() == Mnemonic::Sete,
        "different test for a pending sky"
    );
    // At the start of a new sky the renderer trades bit 8 for 16, then
    // saves the 67 words compared by next_sky. Some stores trade places.
    let update = image
        .whole(image.user("[FLog::RenderAdvSkyGroup] AdvSky: kDirtySky: all textures ready")?)?;
    let start = update
        .windows(3)
        .position(|w| {
            w[0].code() == Code::And_rm32_imm8
                && w[0].immediate8() == !8
                && w[1].code() == Code::Or_rm32_imm8
                && w[1].immediate8() == 16
                && w[0].op0_register() == w[1].op0_register()
                && w[2].code() == Code::Mov_rm32_r32
                && w[1].op0_register() == w[2].op1_register()
                && w[2].memory_displacement32() == 8
        })
        .context("no sky update")?;
    let base = update[start + 2].memory_base();
    let mut stores: Vec<_> = update[start..]
        .iter()
        .filter(|i| {
            i.op0_kind() == OpKind::Memory
                && i.op1_kind() == OpKind::Register
                && i.memory_base() == base
                && (0x11c..0x228).contains(&i.memory_displacement32())
        })
        .map(|i| (i.memory_displacement32(), i.memory_size().size() as u32))
        .collect();
    stores.sort_unstable();
    let mut end = 0x11c;
    for (offset, width) in stores {
        ensure!(offset == end, "sky parameters changed");
        end += width;
    }
    ensure!(end == 0x228, "incomplete sky parameters");
    Ok([mode.memory_displacement32(), sky.memory_displacement32()])
}

fn light_grid(image: &Image, settled: u32) -> Result<[u32; 2]> {
    let method = |name| {
        anyhow::Ok((*image.pe.derva::<u64>(image.class(name)? + 14 * 8)? - image.base) as u32)
    };
    let wrapper = method(".?AULightGridUnified@Graphics@RBX@@")?;
    let cpu = method(".?AVLightGridCPU@Graphics@RBX@@")?;
    let calls = |w: &[Instruction], offset| {
        w[0].code() == Code::Mov_r64_rm64
            && w[0].op0_register() == Register::RCX
            && w[0].memory_displacement32() == offset
            && w[1].code() == Code::Mov_r64_rm64
            && w[1].memory_base() == Register::RCX
            && w[1].memory_displacement32() == 0
            && w[2].memory_base() == w[1].op0_register()
            && w[2].memory_displacement32() == 14 * 8
    };
    let proxy = image.whole(wrapper)?;
    ensure!(
        proxy.len() == 3
            && calls(&proxy, 16)
            && proxy[2].mnemonic() == Mnemonic::Jmp
            && image
                .whole(settled)?
                .windows(3)
                .any(|w| calls(w, 0xcc0) && w[2].mnemonic() == Mnemonic::Call),
        "different light grid owners"
    );
    // Pending changes, async thread, uploads, then both queues in the chunk manager.
    let code = image.whole(cpu)?;
    let fields = |base| {
        code.iter()
            .filter(|i| i.memory_base() == base)
            .map(|i| (i.memory_displacement32(), i.memory_size().size()))
            .collect::<Vec<_>>()
    };
    ensure!(
        fields(Register::RCX)
            == [
                (0xb9, 1),
                (0x18168, 1),
                (0x18180, 8),
                (0x18178, 8),
                (0x18128, 8)
            ]
            && fields(Register::RDX) == [(0x53480, 8), (0x53478, 8), (0x53498, 8), (0x53490, 8)]
            && code.iter().any(|i| i.op0_register() == Register::RDX
                && i.memory_base() == Register::RCX
                && i.memory_displacement32() == 0x18128),
        "different light grid queues"
    );
    Ok([wrapper, cpu])
}

/// The texture factory forwards the flags in argument ten as argument
/// eleven to the device, inserting the number of array slices before it.
fn texture_flags(image: &Image, owner: u32) -> Result<Vec<(u32, u32, u32)>> {
    let code = image.whole(owner)?;
    let mut flags = Vec::new();
    for w in code.windows(12) {
        let arg = &w[0];
        if arg.code() != Code::Mov_rm32_imm32
            || arg.memory_base() != Register::RSP
            || arg.memory_displacement32() != 72
            || !matches!(arg.immediate32(), 13 | 15)
        {
            continue;
        }
        let Some(call) = w[10..].iter().find(|i| i.is_call_near()) else {
            continue;
        };
        let factory = call.near_branch_target() as u32;
        let f = image.whole(factory)?;
        if f.len() != 24 {
            continue;
        }
        let (stack, load, store, call) = (f[1], f[6], f[7], f[19]);
        if stack.op0_register() == Register::RSP
            && stack.mnemonic() == Mnemonic::Sub
            && load.code() == Code::Mov_r32_rm32
            && load.memory_base() == Register::RSP
            && load.memory_displacement32() == stack.try_immediate(1)? as u32 + 88
            && store.code() == Code::Mov_rm32_r32
            && store.memory_base() == Register::RSP
            && store.memory_displacement32() == 80
            && store.op1_register() == load.op0_register()
            && call.mnemonic() == Mnemonic::Call
            && call.memory_displacement32() == 448
        {
            flags.push((factory, arg.next_ip32() - 4, arg.immediate32()));
        }
    }
    Ok(flags)
}

fn atlas_upload(image: &Image) -> Result<Vec<u32>> {
    let glyphs = image.user("GlyphAtlas for CoreGui")?;
    let texture = image.nth_call(glyphs, 3)?;
    let sites = texture_flags(image, texture)?;
    ensure!(
        (2..=3).contains(&sites.len())
            && sites.iter().all(|s| s.0 == sites[0].0)
            && sites.iter().any(|s| s.2 == 15)
            && sites.iter().any(|s| s.2 == 13),
        "different atlas textures"
    );
    Ok(sites.into_iter().map(|s| s.1).collect())
}

/// Where the manager writes a rectangle it can either map and unmap the
/// texture or, if the mapping is empty, send the pixels to it directly.
fn texture_map(code: &[Instruction]) -> Option<u32> {
    let method = |i: &Instruction, offset| {
        i.code() == Code::Call_rm64
            && i.memory_base() == Register::RAX
            && i.memory_displacement32() == offset
    };
    let mut found = None;
    for (n, map) in code.iter().enumerate().skip(3) {
        if !method(map, 72) {
            continue;
        }
        let (zero, out, this) = (&code[n - 3], &code[n - 2], &code[n - 1]);
        if map.len() != 3
            || zero.mnemonic() != Mnemonic::Xor
            || zero.op0_register() != Register::R8D
            || zero.op1_register() != Register::R8D
            || out.code() != Code::Lea_r64_m
            || out.op0_register() != Register::RDX
            || out.memory_base() != Register::RBP
            || this.mnemonic() != Mnemonic::Mov
            || this.op0_register() != Register::RCX
            || this.op1_kind() != OpKind::Register
        {
            continue;
        }
        let after = code.get(n + 1..n + 10)?;
        let read = after.iter().find(|i| {
            i.code() == Code::Mov_r64_rm64
                && i.memory_base() == Register::RBP
                && i.memory_displacement32() == out.memory_displacement32()
        })?;
        let branch = after.windows(2).find(|w| {
            read.ip() < w[0].ip()
                && w[0].code() == Code::Test_rm64_r64
                && w[0].op0_register() == read.op0_register()
                && w[0].op1_register() == read.op0_register()
                && w[1].mnemonic() == Mnemonic::Je
        })?[1];
        let direct = code.partition_point(|i| i.ip() < branch.near_branch_target());
        let done = code.get(direct.checked_sub(1)?)?;
        if direct <= n || !method(&code[direct - 2], 80) || !done.is_jmp_short_or_near() {
            continue;
        }
        let end = code.partition_point(|i| i.ip() < done.near_branch_target());
        if end > direct
            && method(&code[end - 1], 32)
            && method(code.get(end + 2)?, 88)
            && found.replace(map.ip32()).is_some()
        {
            return None;
        }
    }
    found
}

fn dynamic_upload(image: &Image) -> Result<[u32; 2]> {
    let mut found = None;
    for init in image.users("DTM texture memory")? {
        for create in image.calls(init)? {
            let [(_, flags, 13)] = texture_flags(image, create)?[..] else {
                continue;
            };
            for user in image.callers(create)? {
                if let Some(map) = texture_map(&image.whole(user)?) {
                    ensure!(
                        found.replace([flags, map]).is_none(),
                        "multiple texture managers"
                    );
                }
            }
        }
    }
    found.context("no direct texture upload")
}

fn headless(image: &Image) -> Headless {
    let near_call = |i: &Instruction| {
        (i.mnemonic() == Mnemonic::Call && i.op0_kind() == OpKind::NearBranch64)
            .then(|| i.near_branch_target() as u32)
    };
    let derived = (|| -> Result<Headless> {
        let sync = image.user(
            "[FLog::RenderSchedulerState] syncDataModels job suppressed, setting to nullptr",
        )?;
        let factory = image.users("Studio.App.RenderScheduler.FailedCreateGameWindow")?;
        let device_error =
            image.user("[FLog::Error] DeviceError encountered, shutting down Studio: (%s) %s")?;
        // The factory and the create_view it calls first both report that failure.
        let create_view = factory
            .iter()
            .filter_map(|&f| image.nth_call(f, 0).ok())
            .find(|first| factory.contains(first))
            .context("no view factory")?;
        // sync first asks the context's RenderThrottleModel (0x28) whether it is suppressed
        // (virtual 4, after push and pop).
        ensure!(
            image.whole(sync)?.windows(3).any(|w| {
                w[0].code() == Code::Mov_r64_rm64
                    && w[0].memory_displacement64() == 0x28
                    && w[1].code() == Code::Mov_r64_rm64
                    && w[2].code() == Code::Call_rm64
                    && w[2].memory_displacement64() == 0x20
            }),
            "sync does not ask the throttle model"
        );
        // sync ends by handing its choice to setDataModel(this, shared_ptr), before the cookie
        // check; that allocates the renderer and constructs it.
        let calls = image.calls(sync)?;
        let set = *calls.iter().rev().nth(1).context("sync makes no call")?;
        let code = image.decode(set)?;
        let size = code
            .iter()
            .position(|i| {
                i.code() == Code::Mov_r32_imm32
                    && i.op0_register() == Register::ECX
                    && i.immediate32() > 0x80
            })
            .context("setDataModel allocates no renderer")?;
        let renderer = code[size..]
            .iter()
            .filter_map(near_call)
            .nth(1)
            .context("setDataModel constructs no renderer")?;

        // Releases add methods to RenderView. By what the others do each is known again, and those
        // with something to go by have to do that too.
        let view = image.class(".?AVRenderView@Graphics@RBX@@")?;
        // create_view hands over the function that registers make: lea rcx, [make]; jmp
        let (make, construct) = image
            .whole(create_view)?
            .iter()
            .filter(|i| i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand())
            .map(|i| i.ip_rel_memory_address() as u32)
            .filter(|&f| image.is_code(f))
            .find_map(|f| {
                let make = image
                    .lea_into(image.tail_jump(f).ok()?, Register::RCX)
                    .ok()?;
                let construct = image.nth_call(make, 1).ok()?;
                let builds = |i: &Instruction| {
                    i.mnemonic() == Mnemonic::Lea && i.ip_rel_memory_address() == u64::from(view)
                };
                let whole = image.whole(construct).ok()?;
                whole.iter().any(builds).then_some((make, construct))
            })
            .context("create_view makes no RenderView")?;
        let methods: Vec<u32> = (0..)
            .map_while(|slot| {
                let va = *image.pe.derva::<u64>(view + 8 * slot).ok()?;
                let method = u32::try_from(va.checked_sub(image.base)?).ok()?;
                image.is_code(method).then_some(method)
            })
            .collect();
        // As many as the bridge has room for.
        ensure!(methods.len() <= 96, "{} view methods", methods.len());
        // It is told whether the headset is a simulated one, mov [this+at],dl, and tells it again.
        let flag = |method: Option<&u32>, kind: Code| {
            let code = image.whole(*method?).ok()?;
            let first = code.first().filter(|i| i.code() == kind)?;
            Some(first.memory_displacement32())
        };
        let mut told = (0..methods.len()).filter(|&n| {
            let told = flag(methods.get(n), Code::Mov_rm8_r8);
            told.is_some() && told == flag(methods.get(n + 1), Code::Movzx_r32_rm8)
        });
        let emulated = (told.next().filter(|_| told.next().is_none()))
            .context("not one view method keeps a flag that the next one tells")?
            as u32;
        let mut numbers = [0; View::Count as usize + 1];
        for (n, number) in numbers.iter_mut().enumerate() {
            *number = match n {
                n if n == View::Emulated as usize => emulated,
                n if n == View::IsEmulated as usize => emulated + 1,
                n if n == View::Count as usize => methods.len() as u32,
                _ => image.value(&format!("/render/headless/view/{n}"))?,
            };
        }
        fn one<T>(
            methods: &[u32],
            what: &str,
            place: u32,
            is: impl Fn(u32) -> Option<T>,
        ) -> Result<T> {
            let found = methods.iter().enumerate();
            let mut found: Vec<_> = found.filter_map(|(n, &m)| Some((n, is(m)?))).collect();
            ensure!(found.len() == 1, "{} view methods {what}", found.len());
            let (n, told) = found.remove(0);
            ensure!(n as u32 == place, "view methods {what} at {n}, not {place}");
            Ok(told)
        }
        let number = |method: View| numbers[method as usize];
        // currentWorkspace(): mov rcx, [this+DataModel]; add rcx, workspace_of; jmp workspace
        let (model, workspace_of, workspace) = one(
            &methods,
            "get the workspace",
            number(View::Workspace),
            |m| {
                let [model, add, jump, ..] = image.whole(m).ok()?[..] else {
                    return None;
                };
                (add.code() == Code::Add_rm64_imm32 && jump.code() == Code::Jmp_rel32_64).then(
                    || {
                        let workspace = jump.near_branch_target() as u32;
                        (model.memory_displacement32(), add.immediate32(), workspace)
                    },
                )
            },
        )?;
        // renderPrepare tail-calls its implementation, which asks for the UI root service three
        // times around the state it writes; no other calls repeat at these distances.
        let (prepare, code, calls, start) = one(
            &methods,
            "update the viewport",
            number(View::Prepare),
            |m| {
                let prepare = *image.calls(m).ok()?.last()?;
                let code = image.whole(prepare).ok()?;
                let calls: Vec<(usize, u32)> = code
                    .iter()
                    .enumerate()
                    .filter_map(|(at, i)| Some((at, near_call(i)?)))
                    .collect();
                let mut starts = (0..calls.len().saturating_sub(9)).filter(|&i| {
                    let c = |k: usize| calls[i + k].1;
                    c(0) == c(4) && c(0) == c(6) && c(1) != c(0) && c(5) != c(0) && c(7) != c(0)
                });
                let (start, None) = (starts.next()?, starts.next()) else {
                    return None;
                };
                drop(starts);
                Some((prepare, code, calls, start))
            },
        )?;
        let call = |k: usize| calls[start + k];
        let before = |at: usize, reg: Register, code_of: Code| {
            code[..at]
                .iter()
                .rev()
                .take(6)
                .find(|i| i.code() == code_of && i.op0_register() == reg)
                .with_context(|| format!("no {reg:?} for the call at {:#x}", code[at].ip()))
        };
        let lea = |at, reg| before(at, reg, Code::Lea_r64_m).map(|i| i.memory_displacement32());
        // Some builds ask for settings before choosing the near plane.
        let plane = |i| before(i, Register::XMM1, Code::Movss_xmm_xmmm32);
        let (camera_near, near) = match plane(call(9).0) {
            Ok(near) => (call(9).1, near),
            Err(_) => {
                let set = image.value("/render/headless/camera_near")?;
                let mut sets = calls[start..].iter().filter(|c| c.1 == set);
                let (Some(&(at, _)), None) = (sets.next(), sets.next()) else {
                    bail!("no unique near plane setter")
                };
                (set, plane(at)?)
            }
        };
        ensure!(
            near.is_ip_rel_memory_operand(),
            "the near plane is no constant"
        );
        let near = u32::from_le_bytes(
            image
                .pe
                .derva_slice::<u8>(near.ip_rel_memory_address() as u32, 4)?
                .try_into()?,
        );
        let at = calls
            .iter()
            .position(|&(_, t)| t == workspace)
            .context("prepare asks for no workspace")?;
        let camera_of = code[calls[at].0..]
            .iter()
            .find(|i| i.code() == Code::Lea_r64_m && i.op0_register() == Register::RCX)
            .context("prepare asks for no camera")?
            .memory_displacement32();
        // setViewport posts a function table whose first entry runs on the DataModel:
        // canWrite(DataModel); screen(DataModel + container_of); screen_size(service, w, h)
        let (can_write, screen, screen_size) =
            one(&methods, "post the size", number(View::SetViewport), |m| {
                let post = image.whole(image.tail_jump(m).ok()?).ok()?;
                let lea = (post.iter())
                    .find(|i| i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand())?;
                let table = lea.ip_rel_memory_address() as u32;
                let task = image.pe.derva::<u64>(table).ok()?.checked_sub(image.base)?;
                let task = u32::try_from(task).ok().filter(|&t| image.is_code(t))?;
                let [can_write, screen, size] = image.calls(task).ok()?[..] else {
                    return None;
                };
                let height = |i: &Instruction| {
                    i.op0_register() == Register::R8D && i.op1_kind() == OpKind::Memory
                };
                (image.whole(task).ok()?.iter().any(height)).then_some((can_write, screen, size))
            })?;
        // One passes its flag on to the DataModel, if it has one: test; jne shown; ret
        let shown = one(
            &methods,
            "tell that they are shown",
            number(View::Shown),
            |m| {
                let [held, _, jump, ret, ..] = image.whole(m).ok()?[..] else {
                    return None;
                };
                (held.memory_displacement32() == model
                    && jump.code() == Code::Jne_rel32_64
                    && ret.mnemonic() == Mnemonic::Ret)
                    .then(|| jump.near_branch_target() as u32)
            },
        )?;
        // engine = [view]; if files([engine + files_of]) == 0 ...; [[engine + meshes_of] + meshes]
        // against 0; and, before the textures, the byte [[engine + eager_of] + eager] against 0
        let mut waits = one(
            &methods,
            "tell whether all is loaded",
            number(View::Settled),
            |m| {
                let code = image.whole(m).ok()?;
                let at = (code.iter().position(|i| near_call(i).is_some())).filter(|&at| at > 1)?;
                let files = image.whole(near_call(&code[at])?).ok()?;
                let held = |kind: Code| {
                    let pair = code.windows(2).find(|w| {
                        w[0].code() == Code::Mov_r64_rm64
                            && w[1].code() == kind
                            && w[0].op0_register() == w[1].memory_base()
                            && w[1].immediate(1) == 0
                    })?;
                    Some((
                        pair[0].memory_displacement32(),
                        pair[1].memory_displacement32(),
                    ))
                };
                let (meshes_of, meshes) = held(Code::Cmp_rm32_imm8)?;
                // Studio 0.750 has no such setting.
                let (eager_of, eager) = held(Code::Cmp_rm8_imm8).unwrap_or_default();
                // The question about the textures: mov rcx,[engine+textures_of]; ready(), or the second
                // one where they are held in a register: mov rcx,textures; ready()
                let held = code
                    .iter()
                    .find(|i| i.op0_register() == Register::RBX && i.op1_kind() == OpKind::Memory);
                let asks = |of: Register| {
                    let asks = code.windows(2).filter(move |w| {
                        w[0].op0_register() == Register::RCX
                            && (w[0].op1_register() == of
                                || of == Register::None && w[0].op1_kind() == OpKind::Memory)
                    });
                    asks.filter_map(|w| Some((w[0].memory_displacement32(), near_call(&w[1])?)))
                };
                let (textures_of, textures) = match (held, asks(Register::RBX).nth(1)) {
                    (Some(held), Some((_, ready))) => (held.memory_displacement32(), ready),
                    _ => asks(Register::None).nth(1)?,
                };
                // Its last question: mov rcx,[textures+loads_of]; any(), with mov eax,[rbx+loads]
                let loads = || {
                    let code = image.whole(textures).ok()?;
                    let (of, any) = code.windows(2).rev().find_map(|w| {
                        let queue = w[0].op0_register() == Register::RCX
                            && w[0].op1_kind() == OpKind::Memory;
                        queue.then_some((w[0].memory_displacement32(), near_call(&w[1])?))
                    })?;
                    let any = image.whole(any).ok()?;
                    let count = any.iter().find(|i| {
                        i.code() == Code::Mov_r32_rm32 && i.memory_base() == Register::RBX
                    })?;
                    Some((of, count.memory_displacement32()))
                };
                let (loads_of, loads) = loads().unwrap_or_default();
                Some(Waits {
                    engine: code[at - 2].memory_displacement32(),
                    files_of: code[at - 1].memory_displacement32(),
                    files: files[0].memory_displacement32(),
                    meshes_of,
                    meshes,
                    textures_of,
                    textures,
                    loads_of,
                    loads,
                    eager_of,
                    eager,
                })
            },
        )?;
        // It has the reflections come from exactly where the camera is.
        let (rays, reflections, env_map) = one(
            &methods,
            "tell whether the reflections are done",
            number(View::Settled),
            |m| {
                let code = image.whole(m).ok()?;
                code.windows(3).find_map(|w| {
                    // The comparison can span several adjacent unwind ranges.
                    let env_map = near_call(&w[2])?;
                    let there = image.pieces(env_map).ok()?;
                    let of = |i: &Instruction, base| {
                        let load = i.op1_kind() == OpKind::Memory && i.memory_base() == base;
                        load.then_some(i.memory_displacement32())
                    };
                    let at: Vec<_> = (there.iter().enumerate())
                        .filter(|(_, i)| i.code() == Code::Ucomiss_xmm_xmmm32)
                        .filter_map(|(n, i)| of(i, Register::RAX).map(|d| (n, d)))
                        .collect();
                    let [(compare, from), _, _, (_, to), _, _] = at[..] else {
                        return None;
                    };
                    let rays = (there[..compare].iter().rev())
                        .filter(|i| i.op0_register() == Register::RAX)
                        .find_map(|i| of(i, Register::RBX))?;
                    let camera = (there.iter())
                        .filter(|i| i.code() == Code::Movsd_xmm_xmmm64)
                        .find_map(|i| of(i, Register::RDX))?;
                    let [scene, map] = [&w[0], &w[1]].map(Instruction::memory_displacement32);
                    // First the queue must be empty. After the six coordinates it
                    // checks the blend and the dirty byte among the four flags before it.
                    let reflections = || {
                        let queue = there.iter().find(|i| {
                            i.code() == Code::Cmp_rm64_imm8
                                && i.memory_base() == Register::RCX
                                && i.immediate8() == 0
                        })?;
                        let blend = there[compare..].windows(3).find_map(|w| {
                            let blend = of(&w[0], Register::RBX)?;
                            (w[0].code() == Code::Comiss_xmm_xmmm32
                                && w[2].code() == Code::Cmp_rm8_r8
                                && w[2].memory_base() == Register::RBX
                                && w[2].memory_displacement32() + 3 == blend)
                                .then_some(blend)
                        })?;
                        Some([queue.memory_displacement32(), blend])
                    };
                    Some(([scene, map, rays, camera, from, to], reflections(), env_map))
                })
            },
        )?;
        // mov rbx,[scene + clouds]; ..; mov rcx,rbx; done(rbx), whose end takes one from the other
        let clouds = one(
            &methods,
            "tell whether the clouds before the sun are done",
            number(View::Settled),
            |m| {
                let code = image.whole(m).ok()?;
                let of = |i: &Instruction| {
                    (i.memory_base() == Register::RBX).then(|| i.memory_displacement32())
                };
                (1..code.len() - 1).find_map(|at| {
                    let moved = code[at].op0_register() == Register::RCX
                        && code[at].op1_register() == Register::RBX;
                    let done = image
                        .whole(near_call(&code[at + 1])?)
                        .ok()
                        .filter(|_| moved)?;
                    let [now, last] = done.windows(2).find_map(|w| {
                        let both = [Code::Movss_xmm_xmmm32, Code::Subss_xmm_xmmm32];
                        ([w[0].code(), w[1].code()] == both).then_some([of(&w[0])?, of(&w[1])?])
                    })?;
                    let zero = |kind| {
                        (done.iter().rev())
                            .filter(|i| i.code() == kind && i.immediate(1) == 0)
                            .find_map(of)
                    };
                    let held = (code[..at].iter().rev()).find(|i| {
                        i.code() == Code::Mov_r64_rm64 && i.op0_register() == Register::RBX
                    })?;
                    Some([
                        held.memory_displacement32(),
                        zero(Code::Cmp_rm8_imm8)?,
                        zero(Code::Cmp_rm32_imm8)?,
                        now,
                        last,
                    ])
                })
            },
        )?;
        // The one number it writes in two places: the first count, and what later ones make of it.
        let mut pieces: Vec<_> = (image.whole(image.user("updateTerrainPerform")?)?.iter())
            .filter(|i| i.code() == Code::Movss_xmmm32_xmm && i.is_ip_rel_memory_operand())
            .map(|i| i.ip_rel_memory_address() as u32)
            .collect();
        pieces.dedup();
        let [pieces] = pieces[..] else {
            bail!("the pieces of terrain in a frame are at {pieces:x?}");
        };
        // The step that draws gives `levels` the place of the eye. Unless the byte in the grid says that
        // the step before it did both, `build` follows, which that one calls too.
        let mut terrain = || -> Result<_> {
            let load = |i: &Instruction| {
                let base = (i.code() == Code::Mov_r64_rm64).then(|| i.memory_base())?;
                (base != Register::None)
                    .then(|| (i.op0_register(), base, i.memory_displacement32()))
            };
            let compared = |i: &Instruction, base| {
                (i.code() == Code::Cmp_rm8_imm8 && i.memory_base() == base)
                    .then(|| i.memory_displacement32())
            };
            let prepare = image.user("updateTerrainPrepare")?;
            // Both have an int3 in the middle, where `calls` ends.
            let before: Vec<_> = image.whole(prepare)?.iter().filter_map(near_call).collect();
            let code = image.whole(image.user("updateTerrainPerform")?)?;
            let found: Vec<_> = (code.windows(5).enumerate())
                .filter_map(|(at, w)| {
                    let (scene, terrain, scene_of) = load(&w[0])?;
                    let (eye, _, eye_of) = load(&w[1]).filter(|l| l.1 == scene)?;
                    let given = eye == Register::RDX
                        && w[2].mnemonic() == Mnemonic::Add
                        && w[2].op0_register() == eye
                        && w[3].mnemonic() == Mnemonic::Mov
                        && w[3].op0_register() == Register::RCX
                        && w[3].op1_register() == terrain;
                    let levels = near_call(&w[4]).filter(|_| given)?;
                    let after = &code[at + 5..];
                    let build = after.iter().find_map(near_call)?;
                    let grid = after.windows(2).find_map(|w| {
                        let (grid, _, of) = load(&w[0]).filter(|l| l.1 == terrain)?;
                        Some([of, compared(&w[1], grid)?])
                    })?;
                    let eye = [scene_of, eye_of, w[2].immediate(1) as u32];
                    before
                        .contains(&build)
                        .then_some((levels, build, eye, grid))
                })
                .collect();
            let [(levels, build, eye, grid)] = found[..] else {
                bail!("the terrain that changed is found and built by {found:x?}");
            };
            // It asks for the byte, counts in the terrain what it gives to the queue, and compares both
            // ends of the list it takes that from.
            let code = image.whole(build)?;
            // The terrain queue already has this setting in engines whose
            // general loading query does not yet look at it.
            if waits.eager_of == 0 {
                let eager = image.value("/render/headless/waits/eager")?;
                let mut candidates = code.windows(3).filter_map(|w| {
                    let (engine, _, scene) = load(&w[0])?;
                    let (settings, base, of) = load(&w[1])?;
                    (scene == eye[0] && engine == base && compared(&w[2], settings) == Some(eager))
                        .then_some(of)
                });
                let (Some(of), None) = (candidates.next(), candidates.next()) else {
                    bail!("no unique terrain queue setting")
                };
                waits.eager_of = of;
                waits.eager = eager;
            }
            ensure!(
                code.windows(3).any(|w| {
                    load(&w[0]).is_some_and(|(settings, _, of)| {
                        let eager = |i| compared(i, settings) == Some(waits.eager);
                        of == waits.eager_of && w[1..].iter().any(eager)
                    })
                }),
                "{build:#x} builds terrain without a look at the byte"
            );
            let terrain = (code.iter())
                .find(|i| i.mnemonic() == Mnemonic::Mov && i.op1_register() == Register::RCX)
                .context("it does not keep the terrain")?
                .op0_register();
            let mut counts: Vec<_> = (code.iter())
                .filter(|i| i.code() == Code::Inc_rm32 && i.has_lock_prefix())
                .filter(|i| i.memory_base() == terrain)
                .map(Instruction::memory_displacement32)
                .collect();
            counts.dedup();
            let mut lists: Vec<_> = (code.windows(2))
                .filter(|w| {
                    w[0].code() == Code::Mov_r64_rm64
                        && w[1].code() == Code::Cmp_rm64_r64
                        && w[0].op0_register() == w[1].op1_register()
                        && w.iter().all(|i| i.memory_base() == terrain)
                        && w[0].memory_displacement32() == w[1].memory_displacement32() + 8
                })
                .map(|w| w[1].memory_displacement32())
                .collect();
            lists.dedup();
            let ([count], [list]) = (&counts[..], &lists[..]) else {
                bail!("{build:#x} counts terrain at {counts:x?} and lists it at {lists:x?}");
            };
            Ok(Terrain {
                prepare,
                prepare_prologue: prologue(image, prepare)?,
                levels,
                levels_prologue: prologue(image, levels)?,
                build,
                eye,
                grid,
                count: *count,
                list: *list,
            })
        };
        let terrain = without("build of changed terrain", terrain());
        let terrain = (waits.eager_of != 0).then(|| terrain.unwrap_or_default());
        // It allocates a view and calls its constructor, which names RenderView's methods. The one
        // that makes a part of a view asks for the scale between the two.
        one(&methods, "make another view", number(View::Another), |m| {
            let names = |i: &Instruction| {
                i.is_ip_rel_memory_operand() && i.ip_rel_memory_address() as u32 == view
            };
            let [_, build] = image.calls(m).ok()?[..] else {
                return None;
            };
            image.whole(build).ok()?.iter().any(names).then_some(())
        })?;
        // mov rcx, [rcx]; xor edx, edx; jmp setParent
        let take_out = one(
            &methods,
            "take their object out of a place",
            number(View::Bind),
            |m| {
                let job = |&slot: &u32| {
                    let job = image.pe.derva::<u64>(slot).ok()?.checked_sub(image.base)?;
                    let code = image.pe.derva_slice::<u8>(job as u32, 6).ok()?;
                    (code == [0x48, 0x8B, 0x09, 0x33, 0xD2, 0xE9]).then_some(())
                };
                (image.whole(m).ok()?.iter())
                    .filter(|i| i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand())
                    .map(|i| i.ip_rel_memory_address() as u32)
                    .find(|slot| job(slot).is_some())
            },
        )?;
        // It swaps the mark of a lost device in the engine for its flag:
        // mov r8, [this + engine]; movzx eax, [r8 + mark]; mov [r8 + mark], dl; ret
        one(
            &methods,
            "tell of a lost device",
            number(View::TakeLost),
            |m| {
                let [_, read, write, ret, ..] = image.whole(m).ok()?[..] else {
                    return None;
                };
                (read.code() == Code::Movzx_r32_rm8
                    && write.code() == Code::Mov_rm8_r8
                    && write.op1_register() == Register::DL
                    && read.memory_displacement64() == write.memory_displacement64()
                    && ret.mnemonic() == Mnemonic::Ret)
                    .then_some(())
            },
        )?;
        // Performing ends by telling the profiler that a frame is done, under a tag of its own for
        // memory: if (a || !b) { old = tag(new); done(); tag(old); }
        let frame_done = || -> Result<u32> {
            let perform = *image
                .calls(methods[number(View::Perform) as usize])?
                .last()
                .context("no calls")?;
            let code = image.whole(perform)?;
            let mut called: Vec<_> = code.iter().filter_map(near_call).collect();
            called.sort();
            called.dedup();
            called.retain(|&f| {
                let (Ok(code), Ok(calls)) = (image.whole(f), image.calls(f)) else {
                    return false;
                };
                let asks = |i: &&Instruction| {
                    i.code() == Code::Cmp_rm8_imm8 && i.is_ip_rel_memory_operand()
                };
                matches!(calls[..], [tag, _, back] if tag == back)
                    && code.iter().filter(asks).count() == 2
            });
            ensure!(called.len() == 1, "{} functions", called.len());
            Ok(called[0])
        };
        // A switch is registered as { name, length, value, kind }.
        // The engine's own switch: `ContentProvider:PreloadAsync` downloads images and leaves the
        // renderer out, which otherwise loads them and answers.
        let skip = "DebugContentProviderSkipPreloadFromTextureManager";
        let switch = |name: &str| -> Result<u32> {
            let slots = image.ro_pointer_slots_many(&[image.text(name)?]);
            let word = |at: u32| image.pe.derva::<u64>(at).copied();
            // A switch others can follow has a second record without a value.
            let mut values = (slots.concat().into_iter())
                .filter(|slot| word(slot + 8).is_ok_and(|n| n == name.len() as u64))
                .filter_map(|slot| word(slot + 16).ok()?.checked_sub(image.base));
            let (Some(value), None) = (values.next(), values.next()) else {
                bail!("{name} is not registered once");
            };
            Ok(value as u32)
        };
        // Before the registration table, the reads of the switch in the
        // engine still agree on its location. It must be writable data.
        let setting = |name, key| {
            switch(name).or_else(|e| {
                if !image.ro_pointer_slots_many(&[image.text(name)?])[0].is_empty() {
                    return Err(e);
                }
                let at = image.value(&format!("/render/headless/{key}"))?;
                let data = image.pe.section_headers().iter().any(|s| {
                    s.Characteristics & (IMAGE_SCN_MEM_WRITE | IMAGE_SCN_MEM_EXECUTE)
                        == IMAGE_SCN_MEM_WRITE
                        && (s.VirtualAddress..s.VirtualAddress + s.VirtualSize).contains(&at)
                });
                if data { Ok(at) } else { Err(e) }
            })
        };
        let skip_textures = setting(skip, "skip_textures")?;
        let hide_pointer = setting("HideCursorForNonMouseUsers", "hide_pointer")?;
        let quality = setting("DebugFRMQualityLevelOverride", "quality")?;
        // `QEngineWidget::focusInEvent`, by the name it is noted with: mov rcx,[view+view_input]
        let view_input = without("input of a view", {
            image.user("focusInEvent").and_then(|f| {
                let code = image.whole(f)?;
                let taken = code.iter().find(|i| {
                    i.code() == Code::Mov_r64_rm64
                        && i.op0_register() == Register::RCX
                        && !matches!(
                            i.memory_base(),
                            Register::None | Register::RSP | Register::RIP
                        )
                });
                Ok(taken.context("it takes nothing")?.memory_displacement32())
            })
        })
        .unwrap_or_default();
        // The end of a frame asks the settings for it: mov eax,[rcx+quality_set]; ret
        let mut getters = image.calls(image.user("FrameRateManager::submitCurrentFrame")?)?;
        getters.sort_unstable();
        getters.dedup();
        let getters = getters
            .into_iter()
            .filter_map(|f| match image.whole(f).ok()?[..] {
                [get, ret] if get.code() == Code::Mov_r32_rm32 && ret.code() == Code::Retnq => {
                    (get.memory_base() == Register::RCX).then(|| get.memory_displacement32())
                }
                _ => None,
            });
        let [quality_set] = getters.collect::<Vec<_>>()[..] else {
            bail!("the end of a frame does not read one quality level");
        };
        // It ends with another step: inc [room+step]; mov [room],0
        let room = || -> Result<_> {
            let look = image.user("EnvMapRaycastContext::raycastProcessingTask")?;
            let mut code = image.whole(look)?;
            code.retain(|i| i.mnemonic() != Mnemonic::Nop);
            let steps = code.windows(2).filter(|w| {
                w[0].code() == Code::Inc_rm32
                    && w[1].code() == Code::Mov_rm32_r32
                    && w[0].memory_base() == w[1].memory_base()
                    && w[1].memory_displacement32() == 0
            });
            let [step] = steps.collect::<Vec<_>>()[..] else {
                bail!("{look:#x} does not count its steps once");
            };
            Ok((
                look,
                prologue(image, look)?,
                step[0].memory_displacement32(),
            ))
        };
        let (room, room_prologue, room_step) =
            without("search for the room around the camera", room()).unwrap_or_default();
        let unseen = UNSEEN.map(|name| {
            without("switch of what a person looks at", switch(name)).unwrap_or_default()
        });
        let (loaded, texture, images) =
            without("question whether an image is loaded", loaded(image)).unwrap_or_default();
        let shoot = shoot(image, methods[number(View::Bind) as usize])
            .and_then(|f| Ok((f, prologue(image, f)?)));
        let (shoot, shoot_prologue) =
            without("way of a script's picture to the view", shoot).unwrap_or_default();
        let (descriptions, description_field) =
            without("descriptions of the classes", descriptions(image)).unwrap_or_default();
        let (view_services, lod_data, lighting) =
            without("view services", view_services(image, screen)).unwrap_or_default();
        let (terrain_row, terrain_row_exits) = terrain_row(image).unwrap_or_default();
        let (slides, text_measure, cursor_indices) =
            without("moving a text to its cursor", slides(image)).unwrap_or_default();
        let selection = without("a hidden selection", selection(image)).unwrap_or_default();
        Ok(Headless {
            view: numbers,
            typesetter: without("typesetter cleanup", typesetter(image)).unwrap_or_default(),
            fit_font: without("TextScaled font lookup", fit_font(image)),
            counters: without("counters that outlive the renderer", counters(image))
                .unwrap_or_default(),
            insert_object: without("Insert Object menu", insert_object(image)).unwrap_or_default(),
            descriptions,
            description_field,
            insert_service: without("Insert Service dialog", insert_service(image))
                .unwrap_or_default(),
            create_view,
            create_view_prologue: prologue(image, create_view)?,
            renderer,
            renderer_prologue: prologue(image, renderer)?,
            panels: without("drawing plugin panels", panels(image, renderer)).unwrap_or_default(),
            dock_layout: without("restoring plugin panels", dock_layout(image)).unwrap_or_default(),
            pose: without(
                "poses of a headset",
                pose(image, methods[number(View::Headset) as usize]),
            )
            .unwrap_or_default(),
            unworn: without(
                "frames without a headset",
                unworn(image, methods[number(View::Headset) as usize]),
            )
            .unwrap_or_default(),
            worn_headset: without(
                "the headset on the computer",
                image.user("VRServiceManager::enableVROnDataModel"),
            )
            .unwrap_or_default(),
            view_services,
            lod_data,
            lighting,
            video: without("video capture", video(image)).unwrap_or_default(),
            make,
            make_prologue: prologue(image, make)?,
            construct,
            device_error,
            device_error_prologue: prologue(image, device_error)?,
            unreleased_adapters: without("DXGI adapter release", unreleased_adapters(image)),
            allocation_time: without("allocation timing", allocation_time(image)),
            looks_refused: without("end without a character's texture", looks_refused(image)),
            bind_refused: without("box of a view without its world", bind_refused(image)),
            take_out,
            workspace,
            workspace_of,
            camera_of,
            room,
            room_prologue,
            room_step,
            container_of: lea(call(4).0, Register::RCX)?,
            camera_viewport: call(3).1,
            gui: call(0).1,
            gui_rect: call(5).1,
            insets: call(7).1,
            insets_of: lea(call(7).0, Register::RDX)?,
            camera_base: lea(call(7).0, Register::RCX)?,
            camera_near,
            near,
            screen,
            screen_size,
            can_write,
            shown,
            skip_textures,
            preload: without("asset preload results", preload(image)).unwrap_or_default(),
            preload_failed: without(
                "warning of a failed asset",
                preload(image).and_then(|p| preload_failed(image, p[0])),
            )
            .unwrap_or_default(),
            drawn_assets: without(
                "images that a script loads on a test's server",
                drawn_assets(image, skip_textures),
            )
            .unwrap_or_default(),
            is_client: without(
                "side of a test",
                image
                    .user("IsClient")
                    .and_then(|f| image.lea_into(f, Register::RAX)),
            )
            .unwrap_or_default(),
            hide_pointer,
            view_input,
            quality,
            quality_set,
            unseen,
            frame_done: without("end of a frame for the profiler", frame_done())
                .unwrap_or_default(),
            scene_counts: ["SceneTriangleCount", "SceneDrawcallCount"]
                .map(|name| without(name, scene_count(image, name)).unwrap_or_default()),
            loaded,
            texture,
            images,
            shoot,
            shoot_prologue,
            end_test: image.text("EndTestFromAction")?,
            waits,
            rays,
            reflections,
            clouds,
            sky: without("sky update", sky(image, env_map)).unwrap_or_default(),
            atlas_upload: without("glyph atlas uploads", atlas_upload(image)).unwrap_or_default(),
            dynamic_upload: without("dynamic texture uploads", dynamic_upload(image))
                .unwrap_or_default(),
            light_grid: without(
                "light grid",
                light_grid(image, methods[number(View::Settled) as usize]),
            )
            .unwrap_or_default(),
            pieces,
            terrain,
            render_key: render_key(image).unwrap_or_default(),
            terrain_cells: terrain_cells(image).unwrap_or_default(),
            terrain_row,
            terrain_row_exits,
            terrain_run: terrain_run(image).unwrap_or_default(),
            terrain_prefetch: terrain_prefetch(image).unwrap_or_default(),
            light_sleep: without("lights on sleeping parts", light_sleep(image))
                .unwrap_or_default(),
            particle_sleep: without(
                "particles on sleeping parts",
                sleeping_binding(image, "CustomEmitter"),
            )
            .unwrap_or_default(),
            legacy_particle_sleep: without(
                "fire, smoke and sparkles on sleeping parts",
                sleeping_binding(image, "ParticleEmitter"),
            )
            .unwrap_or_default(),
            borrow: without("borrowing a DataModel", borrow(image)).unwrap_or_default(),
            gui_tree: without("finding interfaces at a point", gui_tree(image)).unwrap_or_default(),
            screen_gui: without("a ScreenGui", image.class(".?AVScreenGui@RBX@@"))
                .unwrap_or_default(),
            selection,
            slides,
            text_measure,
            cursor_indices,
            boards: without("scaled text on a billboard", boards(image, selection))
                .unwrap_or_default(),
            surfaces: without("interfaces on parts", surfaces(image)).unwrap_or_default(),
            moved: Moved::default(),
            effects: Effects::default(),
            players: Players::default(),
            rules: vec![
                format!("waits = what RenderView reads to tell whether all is loaded: {waits:x?}"),
                format!("rays = where it compares the camera's place: {rays:x?}"),
                format!(
                    "create_view = {create_view:#x}, first call of the other function that names FailedCreateGameWindow"
                ),
                format!(
                    "renderer = constructor after the allocation in {set:#x}, called last by {sync:#x}"
                ),
                format!("make = {make:#x}, registered by create_view, constructs a RenderView"),
                format!(
                    "viewport state = calls {start}.. of renderPrepare {prepare:#x} of RenderView {view:#x}"
                ),
                format!(
                    "screen_size = third call of the task RenderView's setViewport posts, after {can_write:#x}"
                ),
                format!("skip_textures = value of the switch {skip}"),
            ],
        })
    })();
    derived.unwrap_or_else(|err| {
        eprintln!(
            "renium-prep: headless derivation failed ({err:#}); headless mode is unavailable"
        );
        Headless {
            rules: vec![format!("DISABLED: {err:#}")],
            ..Default::default()
        }
    })
}

/// The retry, the guard, the login page and the failed start stand alone: a build that hides one
/// keeps the others.
fn auth(image: &Image) -> Auth {
    let one = |what: &str, found: &[u32]| -> Result<u32> {
        ensure!(found.len() == 1, "{} {what}", found.len());
        Ok(found[0])
    };
    let [
        login,
        reauth,
        token,
        forget,
        url,
        code,
        mut external,
        give_up,
    ] = [
        "[FLog::StudioKeyEvents] login (automatic) [start]",
        REAUTHORIZATION,
        "Token request failed {}. err {}. status {}",
        "[FLog::LoginController] Deleting and logging out security cookies",
        "code_challenge_method",
        "InternalLoginAuthCodeReceived",
        "ExternalLoginFlow",
        "[FLog::StudioMain] Fatal exiting due to {}",
    ]
    .map(|text| image.users(text).unwrap_or_default());
    let retry = || -> Result<Auth> {
        let login_fn = one("login functions", &login)?;
        let body = one("reauthorization callbacks", &reauth)?;
        let thunks = image.scan(&[body], Mnemonic::Jmp)?.remove(0);
        let reauth_fn = one("thunks of the reauthorization callback", &thunks)?;
        let held = image.ro_pointer_slots_many(&[login_fn, reauth_fn]);
        let login_slot = one("login slots", &held[0])?;
        let reauth_slot = one("reauthorization callback slots", &held[1])?;
        let limits: Vec<_> = image
            .whole(one("token request functions", &token)?)?
            .iter()
            .filter(|i| {
                i.mnemonic() == Mnemonic::Mov
                    && i.op0_kind() == OpKind::Memory
                    && matches!(i.op1_kind(), OpKind::Immediate32 | OpKind::Immediate32to64)
                    && i.immediate(1) == 3000
            })
            .map(|i| i.next_ip() as u32 - 4)
            .collect();
        let token_limit = one("3 s limits in the token request", &limits)?;
        let reason = captured_reason(image, body)?;
        Ok(Auth {
            login_slot,
            login_fn,
            reauth_slot,
            reauth_fn,
            reason,
            token_limit,
            rules: vec![format!(
                "login = {login_fn:#x} in slot {login_slot:#x}; failed token request = \
                 {reauth_fn:#x} -> {body:#x} in slot {reauth_slot:#x}, reason at +{reason:#x}, \
                 its 3 s limit at {token_limit:#x}"
            )],
            ..Default::default()
        })
    };
    let mut auth = retry().unwrap_or_else(|err| {
        eprintln!("renium-prep: auth hook derivation failed ({err:#}); disabling auth retry");
        Auth {
            rules: vec![format!("DISABLED: {err:#}")],
            ..Default::default()
        }
    });
    let guard = one("sign-out functions", &forget)
        .and_then(|f| one("callers of the sign-out", &image.callers(f)?));
    match guard {
        Ok(f) => {
            auth.forget_fn = f;
            auth.rules.push(format!("sign-out = {f:#x}"));
        }
        Err(err) => auth.rules.push(format!("no sign-out guard: {err:#}")),
    }
    let page = (|| -> Result<[u32; 3]> {
        let url = one("authorize URL functions", &url)?;
        // "ExternalLoginFlow" also names the state's purpose, inside a callee of `url`.
        let inner = image.calls(url)?;
        external.retain(|f| !inner.contains(f));
        let code = one("login answer functions", &code)?;
        Ok([url, code, one("external login functions", &external)?])
    })();
    match page {
        Ok([url, code, external]) => {
            (auth.authorize_url, auth.receive_code, auth.await_browser) = (url, code, external);
            auth.rules.push(format!(
                "authorize URL = {url:#x}, answer = {code:#x}, external login = {external:#x}"
            ));
        }
        Err(err) => auth.rules.push(format!("no login page: {err:#}")),
    }
    match one("failed start functions", &give_up) {
        Ok(f) => {
            auth.give_up_fn = f;
            auth.rules.push(format!("failed start = {f:#x}"));
        }
        Err(err) => auth.rules.push(format!("no failed start: {err:#}")),
    }
    auth
}

const REAUTHORIZATION: &str =
    "[FLog::LoginController] AuthTokenRefresh, Reauthorization required for stage: '{}'";

/// After its log text, the reauthorization callback reads two captured strings: the stage, which
/// the text names, and the reason.
fn captured_reason(image: &Image, body: u32) -> Result<u32> {
    let code = image.decode(body)?;
    let text = u64::from(image.text(REAUTHORIZATION)?);
    let at = code
        .iter()
        .position(|i| i.is_ip_rel_memory_operand() && i.ip_rel_memory_address() == text)
        .context("the reauthorization callback does not load its text")?;
    let mut fields = code[at..].windows(8).filter(|w| {
        let i = &w[0];
        i.mnemonic() == Mnemonic::Lea
            && !matches!(
                i.memory_base(),
                Register::RSP | Register::RBP | Register::RIP
            )
            && i.memory_index() == Register::None
            && (1..0x100).contains(&i.memory_displacement64())
    });
    let stage = &fields.next().context("no captured stage")?[0];
    fields
        .find(|w| {
            // A string's capacity, 0x18 into it, tells whether its text is in place.
            w[0].memory_base() == stage.memory_base()
                && w[0].memory_displacement64() != stage.memory_displacement64()
                && w[1..].iter().any(|i| {
                    i.mnemonic() == Mnemonic::Cmp
                        && i.memory_base() == w[0].op0_register()
                        && i.memory_displacement64() == 0x18
                })
        })
        .map(|w| w[0].memory_displacement64() as u32)
        .context("no captured reason")
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Where Studio takes, gives up and hands over curl's requests (`Net::web_done`, `web_cancel`,
/// `web_add`), and curl's functions `web_info` and `web_set`. Studio names each call of curl's right
/// behind it.
fn web_ends(image: &Image) -> Result<(Vec<u32>, [u32; 4])> {
    const MULTI: u32 = 0xBAB1E;
    const EASY: u32 = 0xC0DEDBAD;
    let before = |text: &str| -> Result<Instruction> {
        let lit = u64::from(image.text(text)?);
        let code = image.whole(image.user(text)?)?;
        let lea = (code.iter())
            .position(|i| i.is_ip_rel_memory_operand() && i.ip_rel_memory_address() == lit)
            .context("no use of the text")?;
        (code[..lea].iter())
            .rfind(|i| i.is_call_near())
            .copied()
            .with_context(|| format!("no call before {text:?}"))
    };
    let checks = |f: u32, mark: u32| {
        (image.whole(f)).is_ok_and(|code| {
            (code.iter()).any(|i| i.mnemonic() == Mnemonic::Cmp && i.immediate32() == mark)
        })
    };
    let info = before("CURLINFO_PRIVATE")?.near_branch_target() as u32;
    let cancel = before("multi_remove")?;
    let remove = cancel.near_branch_target() as u32;
    let adds = before("multi_add")?;
    let add = adds.near_branch_target() as u32;
    let set = before("CURLMOPT_MAXCONNECTS")?.near_branch_target() as u32;
    let mut ends = (image.calls(image.user("CURLINFO_PRIVATE")?)?.into_iter())
        .filter(|&f| checks(f, MULTI) && !checks(f, EASY))
        .collect::<Vec<_>>();
    ends.dedup();
    let [end] = ends[..] else {
        bail!("{} functions could be curl_multi_info_read", ends.len());
    };
    ensure!(
        checks(info, EASY)
            && [remove, add]
                .iter()
                .all(|&f| checks(f, MULTI) && checks(f, EASY))
            && remove != add
            && checks(set, MULTI)
            && !checks(set, EASY),
        "curl's functions check other marks"
    );
    let mut done = Vec::new();
    for f in image.callers(end)? {
        done.extend(image.calls_of(f, end)?);
    }
    Ok((done, [cancel.ip() as u32, adds.ip() as u32, info, set]))
}

/// curl's `struct Curl_cftype` of HTTP/2 (`Net::web_h2`): the one that has the only function which
/// sends a ping, and beside it one that sends off what waits (`CF_CTRL_FLUSH`).
fn web_h2(image: &Image) -> Result<u32> {
    const FLAGS: u64 = 0x14;
    const CONTROL: usize = 10;
    const PING: usize = 12;
    const FLUSH: u32 = 258;
    let at = |word: &[u8; 8]| u64::from_le_bytes(*word).wrapping_sub(image.base);
    let ping = u64::from(image.user("nghttp2_submit_ping() failed: %s(%d)")?);
    let mut found = Vec::new();
    for &(rva, data, _) in &image.data_sections {
        let tables = data.as_chunks::<8>().0.windows(14).enumerate();
        found.extend(
            tables
                .filter(|(_, t)| at(&t[PING]) == ping)
                .map(|(i, t)| (rva + 8 * i as u32, t)),
        );
    }
    let [(table, t)] = found[..] else {
        bail!("{} tables have curl's ping", found.len());
    };
    let name = image.pe.derva_c_str(at(&t[0]) as u32)?;
    let whole = t[2..].iter().all(|f| image.is_code(at(f) as u32));
    ensure!(
        name.as_ref() == b"HTTP/2" && u64::from_le_bytes(t[1]) == FLAGS && whole,
        "another kind of table"
    );
    // The function takes the numbers of the events that it knows off the third argument one by one.
    let code = image.whole(at(&t[CONTROL]) as u32)?;
    let steps = (code.iter()).filter(|i| {
        matches!(i.mnemonic(), Mnemonic::Sub | Mnemonic::Cmp) && i.op0_register() == Register::R8D
    });
    ensure!(
        steps.map(|i| i.immediate(1) as u32).sum::<u32>() == FLUSH,
        "curl's events have other numbers"
    );
    Ok(table)
}

/// `Net::linked_waits` and what follows it.
fn linked(image: &Image, out: &mut Net) -> Result<()> {
    let calls = |to: u32| -> Result<Vec<u32>> {
        let mut calls = Vec::new();
        for f in image.callers(to)? {
            let code = image.whole(f)?;
            let to = |i: &&Instruction| i.is_call_near() && i.near_branch_target() as u32 == to;
            calls.extend(code.iter().filter(to).map(|i| i.ip() as u32));
        }
        Ok(calls)
    };
    let waits = calls(image.user("LinkedScriptsResult")?)?;
    let put = image.user("Script doesn't exist.")?;
    let [gives] = calls(put)?[..] else {
        bail!("not only one gives a linked script its source");
    };
    let code = image.whole(put)?;
    // The nearer ones count references.
    let far = |i: &&Instruction| {
        i.is_call_near_indirect() && !i.is_ip_rel_memory_operand() && i.memory_displacement64() > 8
    };
    let slots = code.iter().filter(far).collect::<Vec<_>>();
    let [slot] = slots[..] else {
        bail!("{} functions could say where the source lies", slots.len());
    };
    ensure!(!waits.is_empty(), "nobody waits for linked scripts");
    // Whoever loads one counts it, and asks first whether its source may be loaded.
    let counts = image.user("Load Named LinkedSource")?;
    let [loads] = image.users_of(counts)?[..] else {
        bail!("not only one loads a linked script");
    };
    let code = image.whole(loads)?;
    let tested = |w: &&[Instruction]| {
        w[0].is_call_near()
            && w[1].mnemonic() == Mnemonic::Test
            && w[1].op0_register() == Register::AL
    };
    let asks = code.windows(2).filter(tested).collect::<Vec<_>>();
    let [asks] = asks[..] else {
        bail!("{loads:#x} asks {} times", asks.len());
    };
    out.linked_put = gives;
    out.linked_slot = slot.memory_displacement64() as u32;
    out.linked_may = asks[0].ip() as u32;
    out.rules.push(format!(
        "linked_waits = calls {waits:#x?} of the user of \"LinkedScriptsResult\", linked_put = the only call {gives:#x} of the user of \"Script doesn't exist.\", linked_slot = its only far virtual call {:#x}, linked_may = the only call {:#x} with a yes or no in {loads:#x}, which has the user of \"Load Named LinkedSource\"",
        out.linked_slot, out.linked_may
    ));
    out.linked_waits = waits;
    Ok(())
}

fn net(image: &Image) -> Net {
    const CURL_PROLOGUE: [u8; 14] = [
        0x89, 0x54, 0x24, 0x10, 0x4C, 0x89, 0x44, 0x24, 0x18, 0x4C, 0x89, 0x4C, 0x24, 0x20,
    ];
    let mut out = Net::default();
    if let (Ok(lit), Ok(f)) = (image.text("CURLOPT_URL"), image.user("CURLOPT_URL"))
        && let Ok(code) = image.whole(f)
        && let Some(lea) = code.iter().position(|i| {
            i.mnemonic() == Mnemonic::Lea
                && i.is_ip_rel_memory_operand()
                && i.ip_rel_memory_address() == u64::from(lit)
        })
        && let Some(mov) = code[..lea].iter().rposition(|i| {
            i.mnemonic() == Mnemonic::Mov
                && i.op0_register() == Register::EDX
                && i.op1_kind() == OpKind::Immediate32
                && i.immediate32() == 10002
        })
        && let Some(call) = code[mov + 1..lea]
            .iter()
            .find(|i| i.mnemonic() == Mnemonic::Call && i.op0_kind() == OpKind::NearBranch64)
    {
        let target = call.near_branch_target() as u32;
        if image.pe.derva_slice::<u8>(target, 14).ok() == Some(&CURL_PROLOGUE[..]) {
            out.curl_setopt = target;
            out.rules.push(format!(
                "curl_setopt = call after mov edx, 10002 before \"CURLOPT_URL\" in {:#x} -> {target:#x}",
                f
            ));
        }
    }
    let waits = |f: u32| {
        let code = image.whole(f).ok()?;
        let mut goes = code.windows(2).filter(|w| {
            w[0].mnemonic() == Mnemonic::Mov
                && w[0].op0_register() == Register::R8D
                && w[0].op1_kind() == OpKind::Immediate32
                && w[0].immediate32() == 1
                && w[1].mnemonic() == Mnemonic::Jmp
                && w[1].op0_kind() == OpKind::NearBranch64
        });
        let (go, None) = (goes.next()?[1], goes.next()) else {
            return None;
        };
        let mut then = code
            .iter()
            .skip_while(|i| i.ip() != go.near_branch_target());
        let call = then.find(|i| i.mnemonic() == Mnemonic::Call)?;
        (call.op0_kind() == OpKind::NearBranch64).then_some(call.ip() as u32)
    };
    let found = image.users("HttpClient").unwrap_or_default();
    if let [call] = found.into_iter().filter_map(waits).collect::<Vec<_>>()[..] {
        out.web_wait = call;
        out.rules.push(format!(
            "web_wait = call after mov r8d, 1 and jmp in the user of \"HttpClient\": {call:#x}"
        ));
    }
    if let Some((done, calls)) = without("ends of web requests", web_ends(image)) {
        let [cancel, add, info, set] = calls;
        out.rules.push(format!(
            "web_done = calls {done:#x?} of the function in the user of \"CURLINFO_PRIVATE\" that checks curl's mark, web_cancel = the call before \"multi_remove\" {cancel:#x}, web_add = the call before \"multi_add\" {add:#x}, web_info = {info:#x}, web_set = {set:#x} before \"CURLMOPT_MAXCONNECTS\""
        ));
        out.web_done = done;
        [out.web_cancel, out.web_add, out.web_info, out.web_set] = calls;
    }
    if let Some(table) = without("curl's HTTP/2", web_h2(image)) {
        out.web_h2 = table;
        out.rules.push(format!(
            "web_h2 = the table with the user of \"nghttp2_submit_ping() failed\", named \"HTTP/2\": {table:#x}"
        ));
    }
    without("linked scripts", linked(image, &mut out));
    if let (Ok(fns), Ok(exc)) = (image.users("AssetMultiPartUpload"), image.pe.exception()) {
        let table = exc.image();
        let mut found = None;
        for s in fns {
            let Ok(idx) = table.binary_search_by_key(&s, |f| f.BeginAddress) else {
                continue;
            };
            let e = table[idx].EndAddress;
            let Ok(head) = image.pe.derva_slice::<u8>(s, (e - s).min(0x80) as usize) else {
                continue;
            };
            let Some(p_r13) = find_bytes(head, &[0x4D, 0x8B, 0xE9, 0x4D, 0x8B, 0xE0]) else {
                continue;
            };
            let p_after_r15 = (p_r13..head.len().saturating_sub(14)).find_map(|k| {
                (head[k..k + 3] == [0x4C, 0x8B, 0xBD] && head[k + 7..k + 10] == [0x4C, 0x89, 0xBD])
                    .then_some(s + k as u32 + 14)
            });
            let tail_start = e.saturating_sub(0x60).max(s);
            let Ok(tail) = image
                .pe
                .derva_slice::<u8>(tail_start, (e - tail_start) as usize)
            else {
                continue;
            };
            let epilogue = (0..tail.len().saturating_sub(24)).find_map(|k| {
                (tail[k..k + 4] == [0x49, 0x8B, 0xCC, 0xE8]
                    && tail[k + 8..k + 13] == [0x90, 0x49, 0x8B, 0xCD, 0xE8]
                    && tail[k + 17..k + 22] == [0x90, 0x49, 0x8B, 0xCF, 0xE8])
                .then_some(tail_start + k as u32)
            });
            if let (Some(src), Some(dst)) = (p_after_r15, epilogue) {
                if found.is_some() {
                    found = None;
                    break;
                }
                found = Some((src, dst));
            }
        }
        if let Some((src, dst)) = found {
            out.upload_src = src;
            out.upload_dst = dst;
            out.rules.push(format!(
                "upload_dispatcher = unique \"AssetMultiPartUpload\" 3-callback epilogue {src:#x} -> {dst:#x}"
            ));
        }
    }
    out
}

/// Each injected dependency pairs the service's key with its RTTI name. Across the
/// consumers, the same LEA into rax precedes the type_info::name call on that interface.
fn name_store(image: &Image) -> Result<[u32; 5]> {
    // MSVC type_info::name receives the descriptor after its vptr.
    let name = image.text(".?AVINameValueStoreManager@@")? - 8;
    let uses = image.users_of(name)?;
    let mut keys = std::collections::BTreeSet::new();
    for &f in &uses {
        let code = image.whole(f)?;
        for (i, op) in code.iter().enumerate() {
            if op.mnemonic() == Mnemonic::Lea
                && op.op0_register() == Register::RCX
                && op.ip_rel_memory_address() == u64::from(name)
            {
                let key = code[..i]
                    .iter()
                    .rev()
                    .take_while(|i| i.mnemonic() != Mnemonic::Call)
                    .find(|i| {
                        i.mnemonic() == Mnemonic::Lea
                            && i.op0_register() == Register::RAX
                            && i.is_ip_rel_memory_operand()
                    })
                    .context("missing service key")?;
                keys.insert(key.ip_rel_memory_address() as u32);
            }
        }
    }
    ensure!(
        uses.len() > 1 && keys.len() == 1,
        "ambiguous INameValueStoreManager keys {keys:x?}"
    );

    // Studio resolves services through container(lookup(*map))->resolve(&key).
    // Match the complete register flow, including the virtual call, across service types.
    let pattern = AhoCorasick::new([b"\x48\x8b\x08\x4c\x8b\x41\x08\x48\x8d\x15"])?;
    let mut paths = std::collections::BTreeSet::new();
    let mut inlined = BTreeMap::<_, HashSet<_>>::new();
    for (lo, code) in crate::pe::code(image.pe) {
        for hit in pattern.find_iter(code) {
            if !code[hit.start()..]
                .get(14..20)
                .is_some_and(|b| b == b"\x48\x8b\xc8\x41\xff\xd0")
            {
                continue;
            }
            let at = hit.start().saturating_sub(20);
            if let Some(b) = code.get(at..at + 40)
                && b.starts_with(b"\x48\x8b\x0d")
                && b[7] == 0xe8
                && &b[12..16] == b"\x48\x8b\xc8\xe8"
            {
                let [map, find, get] = [7, 12, 20].map(|end| crate::pe::rel(code, at, lo, end));
                ensure!(
                    image.is_code(find) && image.is_code(get),
                    "invalid service lookup"
                );
                paths.insert([map, get, find]);
            } else if let Some(at) = hit.start().checked_sub(60)
                && let b = &code[at..]
                // lookup(*map, &index, &domain), then get(index.table[2*index.slot+1]).
                && b.starts_with(b"\x48\x8d\x05")
                && &b[7..11] == b"\x48\x89\x44\x24"
                && &b[12..16] == b"\x4c\x8d\x44\x24"
                && b[11] == b[16]
                && &b[17..21] == b"\x48\x8d\x54\x24"
                && &b[22..25] == b"\x48\x8b\x0d"
                && b[29] == 0xe8
                && &b[34..37] == b"\x8b\x54\x24"
                && b[37] == b[21].wrapping_add(8)
                && &b[38..45] == b"\x48\x03\xd2\x48\x8b\x44\x24"
                && b[45] == b[21]
                && &b[46..56] == b"\x48\x8b\x48\x20\x48\x8b\x4c\xd1\x08\xe8"
            {
                let [domain, map, lookup, get, key] =
                    [7, 29, 34, 60, 74].map(|end| crate::pe::rel(code, at, lo, end));
                inlined
                    .entry([domain, map, lookup, get])
                    .or_default()
                    .insert(key);
            }
        }
    }
    // The same domain must resolve different services. Find a standalone copy
    // of exactly that lookup returning the entry in rax, before the call to get.
    if paths.is_empty() {
        for ([domain, map, lookup, get], services) in inlined {
            if services.len() < 2 || !image.is_code(get) {
                continue;
            }
            for f in image.callers(lookup)? {
                let b = image.pe.derva_slice::<u8>(f, 57)?;
                if b.starts_with(b"\x48\x83\xec\x38\x48\x8d\x05")
                    && crate::pe::rel(b, 0, f, 11) == domain
                    && &b[11..27] == b"\x4c\x8d\x44\x24\x40\x48\x89\x44\x24\x40\x48\x8d\x54\x24\x20\xe8"
                    && crate::pe::rel(b, 0, f, 31) == lookup
                    && &b[31..] == b"\x48\x8b\x4c\x24\x20\x8b\x54\x24\x28\x48\x03\xd2\x48\x8b\x41\x20\x48\x8b\x44\xd0\x08\x48\x83\xc4\x38\xc3"
                {
                    paths.insert([map, get, f]);
                }
            }
        }
    }
    // The linker keeps more than one copy of the lookup at times.
    let [map, get, find] = *paths.first().context("no Studio service lookup")?;
    ensure!(
        paths.iter().all(|p| p[..2] == [map, get]),
        "ambiguous Studio service lookups {paths:x?}"
    );
    Ok([
        map,
        find,
        get,
        *keys.first().unwrap(),
        image.class(".?AVNameValueStoreManager@@")?,
    ])
}

/// The box's updater (it styles "QLabel#MessageBoxTextLabel") picks WarningIcon or AlertIcon
/// by the kind it loads just before its "AlertIcon" reference.
fn widgets(image: &Image) -> Widgets {
    let mut out = Widgets::default();
    let translate = "?translate@QCoreApplication@@SA?AVQString@@PEBD00H@Z";
    if let Ok(f) = image.user("QPlatformTheme")
        && let Ok(slot) = image.import_slot("Qt5Core.dll", translate)
        && let Ok(code) = image.whole(f)
        && code.iter().any(|i| {
            i.mnemonic() == Mnemonic::Call
                && i.is_ip_rel_memory_operand()
                && i.ip_rel_memory_address() == u64::from(slot)
        })
    {
        out.button_text = f;
        out.rules.push(format!(
            "button_text = the one function referencing \"QPlatformTheme\", {f:#x}, calling {translate}"
        ));
    }
    if let (Ok(f), Ok(alert)) = (
        image.user("QLabel#MessageBoxTextLabel"),
        image.text("AlertIcon"),
    ) && let Ok(code) = image.whole(f)
        && let Some(at) = code.iter().position(|i| {
            i.is_ip_rel_memory_operand() && i.ip_rel_memory_address() == u64::from(alert)
        })
        && let Some(kind) = code[..at].iter().rev().find(|i| {
            i.mnemonic() == Mnemonic::Mov
                && i.op0_kind() == OpKind::Register
                && i.op0_register().is_gpr32()
                && i.op1_kind() == OpKind::Memory
                && i.memory_index() == Register::None
                && !matches!(
                    i.memory_base(),
                    Register::RSP | Register::RBP | Register::RIP
                )
        })
    {
        out.popup_icon = kind.memory_displacement32();
        out.rules.push(format!(
            "popup_icon = dword loaded at {:#x} before \"AlertIcon\" in {f:#x}",
            kind.ip()
        ));
    }
    out
}

/// lua_newthread -> luaE_newthread -> luaM_newgco_. Small objects go through
/// newclasspage, large ones straight to the same newpage.
fn new_page(image: &Image, newthread: u32) -> Result<(u32, u8, Option<u32>)> {
    // Both lua_newthread and luaM_newgco_ span several unwind ranges.
    let call = |f, n| {
        image
            .pieces(f)?
            .into_iter()
            .filter(|i| i.code() == Code::Call_rel32_64)
            .nth(n)
            .map(|i| i.near_branch_target() as u32)
            .with_context(|| format!("no call #{n} in {f:#x}"))
    };
    let gc = call(call(newthread, 3)?, 0)?;
    let class = call(gc, 0)?;
    let page = call(gc, 1)?;
    let code = image.whole(class)?;
    let loads = |size| {
        code.iter()
            .any(|i| i.code() == Code::Mov_r32_imm32 && i.immediate32() == size)
    };
    // The compiler now folds the 64-byte header into the dividend for a single page size.
    let page_size = 28 * 1024 - 24;
    let fixed = loads(page_size) && loads(page_size - 64);
    let variable = loads(16360)
        && loads(32744)
        && code.iter().any(|i| {
            i.mnemonic() == Mnemonic::Lea
                && i.memory_base() == Register::R8
                && i.memory_displacement64() as i64 == -64
        });
    ensure!(
        image.calls(class)? == [page] && (variable || fixed),
        "unrecognized Luau page layout at {class:#x}"
    );
    let classes = without("Luau size classes", thread_classes(image, gc, &code));
    Ok((page, prologue(image, page)?, classes))
}

fn thread_classes(image: &Image, gc: u32, class: &[Instruction]) -> Result<u32> {
    // newclasspage reads the block size. The allocator looks up the
    // class of a request up to 1024 bytes in the adjoining signed bytes.
    let table = |code: &[Instruction]| {
        let mut refs = code
            .iter()
            .filter(|i| i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand());
        let at = refs
            .next()
            .context("missing size table")?
            .ip_rel_memory_address() as u32;
        ensure!(refs.next().is_none(), "ambiguous size table");
        Ok(at)
    };
    let sizes = table(class)?;
    let lookup = table(&image.pieces(gc)?)?;
    let data = image.pe.derva_slice::<u8>(sizes, 160 + 1025)?;
    ensure!(
        sizes.is_multiple_of(4)
            && sizes.checked_add(160) == Some(lookup)
            && image
                .data_sections
                .iter()
                .any(|&(base, section, write)| write
                    && sizes >= base
                    && (sizes - base) as usize + data.len() <= section.len())
            && data[..160] == [0; 160]
            && data[160..] == [255; 1025],
        "different Luau size tables"
    );

    // Its leaf initializer has no unwind record. Seven sizes before 64,
    // twelve before 256, eight before 512 and nine through 1024 leave
    // four slots free. The reverse lookup fills only negative bytes.
    let refs = image.refs.get_or_init(|| image.scan_refs());
    let from = refs.partition_point(|&r| r >> 32 < u64::from(sizes));
    for &r in refs[from..]
        .iter()
        .take_while(|&&r| r >> 32 == u64::from(sizes))
    {
        let code = image.pieces(r as u32)?;
        let Some(first) = code.first().filter(|i| {
            i.mnemonic() == Mnemonic::Lea && i.ip_rel_memory_address() == u64::from(sizes)
        }) else {
            continue;
        };
        let immediates = |op| code.iter().filter(move |i| i.code() == op);
        if immediates(Code::Mov_r32_imm32)
            .map(Instruction::immediate32)
            .eq([8, 64, 256, 512, 1023])
            && immediates(Code::Add_rm32_imm8)
                .map(Instruction::immediate8)
                .eq([8, 16, 32, 64])
            && immediates(Code::Mov_rm32_r32)
                .filter(|i| i.memory_base() == first.op0_register() && i.memory_index_scale() == 4)
                .count()
                == 4
            && immediates(Code::Cmp_rm32_imm8).any(|i| i.immediate8() == 64)
            && code.windows(2).any(|w| {
                w[0].code() == Code::Cmp_rm32_imm32
                    && w[0].immediate32() == 1024
                    && w[1].mnemonic() == Mnemonic::Jle
            })
            && code.iter().filter(|i| i.mnemonic() == Mnemonic::Jl).count() == 4
            && code.windows(3).any(|w| {
                w[0].code() == Code::Movzx_r32_rm8
                    && w[0].memory_index() == first.op0_register()
                    && w[0].memory_displacement32() == 160
                    && w[1].mnemonic() == Mnemonic::Test
                    && w[2].mnemonic() == Mnemonic::Jns
            })
        {
            return Ok(sizes);
        }
    }
    bail!("unrecognized Luau size class initializer")
}

/// How the pointer at `base` is read. Each half of it is scrambled with the low half of its own address,
/// in a way that changes from one release to the next: 1 is `half ^ address`, 2 `half - address`,
/// 3 `half + address` and 4 `address - half`.
fn hidden(code: &[Instruction], base: Register) -> Option<u32> {
    let end = (code.iter()).position(|i| i.mnemonic() == Mnemonic::Ret)?;
    let mut ways = code[..end].iter().filter_map(|i| {
        let address = i.op1_register().full_register() == base
            || (i.op1_kind() == OpKind::Memory && i.memory_base() == base);
        let way = match i.mnemonic() {
            Mnemonic::Xor => 1,
            Mnemonic::Sub if i.op1_kind() == OpKind::Memory => 4,
            Mnemonic::Sub => 2,
            Mnemonic::Add => 3,
            _ => return None,
        };
        (address && i.op0_register().is_gpr32()).then_some(way)
    });
    let (low, high) = (ways.next()?, ways.next()?);
    (low == high && ways.next().is_none()).then_some(low)
}

fn own_work(image: &Image, wait: u32, newthread: u32) -> Result<OwnWork> {
    let push = image.user("delayThreadMutex")?;
    let task_wait = image.user("task.wait(t)")?;
    let step = image.user("tweensToAdd: %d")?;
    let run = image.user("[FLog::ScriptContext] Running script %p")?;
    let disp = |i: &Instruction| i.memory_displacement64() as u32;
    let member = |i: &&Instruction, code: Code| {
        i.code() == code
            && i.op1_kind() == OpKind::Memory
            && !i.is_ip_rel_memory_operand()
            && !matches!(i.memory_base(), Register::RSP | Register::RBP)
    };
    // `lea rcx, [context+scheduler]` before the call that queues the thread.
    let scheduler = |caller: u32, queue: Option<u32>| {
        let code = image.whole(caller)?;
        let at = (code.iter())
            .rposition(|i| match queue {
                Some(q) => i.is_call_near() && i.near_branch_target() == u64::from(q),
                None => member(&i, Code::Lea_r64_m) && i.op0_register() == Register::RCX,
            })
            .with_context(|| format!("{caller:#x} queues no thread"))?;
        let lea = (code[..=at].iter().rev())
            .find(|i| member(i, Code::Lea_r64_m) && i.op0_register() == Register::RCX)
            .with_context(|| format!("{caller:#x} takes no scheduler"))?;
        let call = (code[at..].iter())
            .find(|i| i.code() == Code::Call_rel32_64)
            .with_context(|| format!("{caller:#x} makes no call"))?;
        anyhow::Ok((disp(lea), call.near_branch_target() as u32))
    };
    // An entry is appended by `add [vector+8], size`, right after its last member, the wake time.
    // The vector is what a `lea` loaded, or a member of the scheduler itself.
    let appended = |push: u32| {
        let code = image.decode(push)?;
        let add = (code.windows(2))
            .find(|w| {
                w[0].code() == Code::Movsd_xmmm64_xmm
                    && w[1].code() == Code::Add_rm64_imm8
                    && i64::from(disp(&w[0])) + 8 == w[1].immediate8to64()
            })
            .with_context(|| format!("{push:#x} appends no entry that ends with a time"))?;
        let from = (code.iter())
            .find(|i| member(i, Code::Lea_r64_m) && i.op0_register() == add[1].memory_base())
            .map_or(0, disp);
        anyhow::Ok((disp(&add[0]), from + disp(&add[1]) - 8))
    };
    let (in_context, _) = scheduler(task_wait, Some(push))?;
    let (task_due, tasks) = appended(push)?;
    let (same, queue) = scheduler(wait, None)?;
    ensure!(
        same == in_context,
        "wait and task.wait differ in their scheduler"
    );
    let waits = image
        .decode(queue)?
        .windows(2)
        .find(|w| {
            member(&&w[0], Code::Mov_r64_rm64)
                && w[1].code() == Code::Test_rm64_r64
                && w[1].op0_register() == w[0].op0_register()
        })
        .map(|w| disp(&w[0]))
        .context("the queue of wait")?;
    let start = image.nth_call(queue, 1)?;
    let waits_in = (image.decode(start)?.iter())
        .find(|i| member(i, Code::Lea_r64_m) && i.memory_base() == Register::RCX)
        .map(disp)
        .context("the vector of wait")?;
    let (wait_due, _) = appended(image.nth_call(start, 3)?)?;

    // The step of TweenService: the vector of playing tweens, a lock, and the tweens to add.
    let own = (image.whole(step)?.iter())
        .filter(|i| member(i, Code::Lea_r64_m))
        .map(disp)
        .collect::<Vec<_>>();
    let tweens = (own.iter().copied())
        .find(|t| {
            [0x18, 0x20]
                .iter()
                .all(|n| own.contains(&t.wrapping_add(*n)))
        })
        .with_context(|| format!("no lists of tweens in {own:x?}"))?;

    // `TimerService` listens to `Heartbeat` with its last base, whose only method looks through
    // the map for the first node that is due: `lea map, [this+n]; mov head, [map]`, and later
    // `movsd key, [node+k]`.
    let (base, table) = (image
        .vftables(image.text(".?AVTimerService@RBX@@")? - 16)?
        .into_iter())
    .max()
    .context("no TimerService")?;
    let beat = image.whole((*image.pe.derva::<u64>(table)? - image.base) as u32)?;
    let at = (beat.windows(2))
        .position(|w| {
            member(&&w[0], Code::Lea_r64_m)
                && member(&&w[1], Code::Mov_r64_rm64)
                && w[1].memory_base() == w[0].op0_register()
                && disp(&w[1]) == 0
        })
        .context("the map of TimerService")?;
    let timer_due = (beat[at..].iter())
        .find(|i| member(i, Code::Movsd_xmm_xmmm64))
        .map(disp)
        .context("the time in TimerService's map")?;
    let timers = base + disp(&beat[at]);
    // `begin` of the analysis' watcher takes its last timer away and sets a new one.
    let begin =
        "[DFLog::LanguageServiceAnalysisTimeout] LuauInferenceWatcher begin.  Timeout is {}";
    let mut changes = Vec::new();
    for call in image.calls(image.user(begin)?)? {
        if image.whole(call)?.iter().any(|i| disp(i) == timers) {
            changes.push((call, prologue(image, call)?));
        }
    }
    let timer_changes = (changes.try_into())
        .map_err(|c| anyhow::anyhow!("{c:x?} change TimerService's map, not two"))?;

    // luaC_step, which lua_newthread calls first, begins with `interrupt(L, 0)`.
    let gc_step = image.pieces(image.nth_call(newthread, 0)?)?;
    let call = (gc_step.iter())
        .position(|i| i.code() == Code::Call_rm64 && i.op0_kind() == OpKind::Register)
        .context("luaC_step calls no interrupt")?;
    let interrupt = (gc_step[..call].iter())
        .rfind(|i| {
            member(i, Code::Mov_r64_rm64) && i.op0_register() == gc_step[call].op0_register()
        })
        .map(disp)
        .context("luaC_step loads no interrupt")?;

    // A script starts in the state that `add rcx, m; call pick; add rax, n` finds in its context,
    // with `imul rax, index, stride; add rax, k` in `pick`.
    let add = |i: &Instruction| {
        (i.mnemonic() == Mnemonic::Add).then_some(())?;
        u32::try_from(i.try_immediate(1).ok()?).ok()
    };
    let (states, stride, hidden) = (image.whole(run)?.iter())
        .filter(|i| i.is_call_near())
        .find_map(|i| {
            let code = image.decode(i.near_branch_target() as u32).ok()?;
            code.windows(3).enumerate().find_map(|(at, w)| {
                (w[0].op0_register() == Register::RCX && w[1].is_call_near()).then_some(())?;
                let m = add(&w[0])?;
                // The caller either advances rax itself or takes the address into another register.
                let n = match w[2].code() {
                    Code::Lea_r64_m if w[2].memory_base() == Register::RAX => disp(&w[2]),
                    _ if w[2].op0_register() == Register::RAX => add(&w[2])?,
                    _ => return None,
                };
                let hidden = hidden(&code[at + 3..], w[2].op0_register())?;
                let pick = image.decode(w[1].near_branch_target() as u32).ok()?;
                pick.windows(2).find_map(|w| {
                    (w[0].code() == Code::Imul_r64_rm64_imm32).then_some(())?;
                    let stride = w[0].immediate32to64() as u32;
                    Some((m + n + add(&w[1])?, stride, hidden))
                })
            })
        })
        .context("the Luau states of a place")?;
    // The clock of the steps calls the same function where it cannot have its timer, which it starts
    // with one of two others: `lea r, [guesses]; cmp n, 2; cmovge other, r`. That one counts its
    // calls.
    let clock = image.nth_call(push, 0)?;
    let ticks = (image.callers(image.nth_call(clock, 0)?)?.iter())
        .find_map(|&steps| {
            let code = image.whole(steps).ok()?;
            let choice = code.iter().find(|i| i.code() == Code::Cmovge_r64_rm64)?;
            let guesses = image.lea_into(steps, choice.op1_register()).ok()?;
            (image.pieces(guesses).ok()?.iter())
                .find(|i| i.code() == Code::Inc_rm32 && i.is_ip_rel_memory_operand())
                .map(|i| i.ip_rel_memory_address() as u32)
        })
        .context("the ticks of the steps' clock")?;
    // `started(L)`, whose result `movsd` reads. The deadline is a `std::optional<double>`.
    let limits =
        "Script timeout: exhausted allowed execution time for the current resumption point";
    let limits = image.user(limits)?;
    let code = image.whole(limits)?;
    let at = (code.windows(2))
        .position(|w| w[0].is_call_near() && w[1].code() == Code::Movsd_xmm_xmmm64)
        .context("when a thread went on")?;
    let since = [code[at].near_branch_target() as u32, disp(&code[at + 1])];
    let deadline = (code.iter())
        .find(|i| member(i, Code::Comisd_xmm_xmmm64))
        .context("the deadline of all scripts")?;
    let context = (code[..at].iter())
        .find(|i| member(i, Code::Lea_r64_m) && (disp(i) as i32) < 0)
        .context("the context of the limits")?;
    let timeout = (code[at + 2..].iter())
        .find(|i| member(i, Code::Movsd_xmm_xmmm64))
        .context("the seconds of a script")?;
    let mut asked = (code[..at].iter().rev())
        .filter(|i| i.is_call_near())
        .map(|i| i.near_branch_target() as u32);
    let (now, began) = asked
        .next()
        .zip(asked.next())
        .context("the clock of the limits")?;
    let ask = request_cancel(image)?;
    Ok(OwnWork {
        clock,
        ticks,
        tasks: in_context + tasks,
        task_due,
        waits: in_context + waits,
        waits_in,
        wait_due,
        tweens,
        new_tweens: tweens + 0x20,
        timers,
        timer_due,
        timer_changes,
        interrupt,
        states,
        stride,
        hidden,
        limits: (limits, prologue(image, limits)?),
        since,
        deadline: disp(deadline) + 8,
        context: disp(context).wrapping_neg(),
        timeout: disp(timeout),
        began: (began, prologue(image, began)?),
        now,
        ask,
    })
}

fn request_cancel(image: &Image) -> Result<[u32; 3]> {
    let cancel = "[FLog::ScriptContext] requestScriptCancellation ignored: refusing to cancel a VM-shared root Node";
    if image.text(cancel).is_err() {
        // Earlier engines lack the diagnostic. The watchdog makes the same
        // request directly, passing the context, callback and a null third argument.
        let ask = image.value("/luau/own_work/ask/0")?;
        let look = image.value("/luau/own_work/ask/2")?;
        let calls = image.referencing(&[look])?;
        let [watch] = calls[0][..] else {
            bail!("no single cancellation request");
        };
        let code = image.whole(watch)?;
        let w = code
            .windows(7)
            .find(|w| {
                w[0].code() == Code::Lea_r64_m
                    && w[1].op0_register() == Register::RCX
                    && w[1].op1_register() == w[0].op0_register()
                    && w[2].mnemonic() == Mnemonic::Test
                    && w[2].op0_register() == w[0].memory_base()
                    && w[3].mnemonic() == Mnemonic::Cmove
                    && w[3].op0_register() == Register::RCX
                    && w[4].mnemonic() == Mnemonic::Xor
                    && w[4].op0_register() == Register::R8D
                    && w[4].op1_register() == Register::R8D
                    && w[5].code() == Code::Lea_r64_m
                    && w[5].op0_register() == Register::RDX
                    && w[5].is_ip_rel_memory_operand()
                    && w[5].ip_rel_memory_address() == u64::from(look)
                    && w[6].is_call_near()
                    && w[6].near_branch_target() == u64::from(ask)
            })
            .context("no cancellation from the limits")?;
        return Ok([ask, w[0].memory_displacement32().wrapping_neg(), look]);
    }
    let cancel = (image.whole(image.user(cancel)?)?.iter())
        .rfind(|i| i.code() == Code::Jmp_rel32_64)
        .context("nothing cancels a script")?
        .near_branch_target() as u32;
    let back = (image.decode(cancel)?.iter())
        .find(|i| i.code() == Code::Add_rm64_imm32 && i.op0_register() == Register::RCX)
        .context("the states of the limits")?
        .immediate32()
        .wrapping_neg();
    Ok([
        image.tail_jump(cancel)?,
        back,
        image.lea_into(cancel, Register::RDX)?,
    ])
}

/// Pixels, vertices, lines, terrain, particles and poses change without a property that tells of it.
/// The engine makes a method with `describe(&method, class(), "name", ..)` and gives it the vftable
/// of its class and signature. Slot 2 calls the function, or slot 1 where that takes Luau's
/// arguments itself. All methods of a class ask the same `class()`.
fn draws(image: &Image) -> Result<Vec<u32>> {
    let describe = image.nth_call(image.user("AddPath")?, 1)?;
    let class = |f: u32| -> Option<u32> {
        let calls = image.calls(f).ok()?;
        let at = calls.iter().position(|&call| call == describe)?;
        calls.get(at.checked_sub(1)?).copied()
    };
    // Behind its type's locator, which ends with its own address; code and texts have none.
    let vftable = |at: u32| -> Option<()> {
        let word = image.pe.derva::<u64>(at.wrapping_sub(8)).ok()?;
        let locator = word.wrapping_sub(image.base) as u32;
        let own = image.pe.derva::<u32>(locator.wrapping_add(20)).ok()?;
        (*own == locator).then_some(())
    };
    // One method of each class whose methods draw.
    let mut classes = Vec::new();
    for name in [
        "AddPath",
        "DrawRectangle",
        "AddTriangle",
        "FillBlock",
        "Emit",
    ] {
        classes.extend(image.users(name)?.into_iter().filter_map(class));
    }
    let mut slots = Vec::new();
    for f in image.scan(&classes, Mnemonic::Call)?.concat() {
        if class(f).is_some_and(|class| classes.contains(&class)) {
            let code = image.whole(f)?;
            let vftables = (code.iter())
                .skip_while(|i| i.near_branch_target() != u64::from(describe))
                .filter(|i| i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand())
                .map(|i| i.ip_rel_memory_address() as u32)
                .filter(|&at| vftable(at).is_some());
            slots.extend(vftables.flat_map(|at| [at + 8, at + 2 * 8]));
        }
    }
    // The Animator's one method that takes only a float: `StepAnimations`.
    let step = ".?AV?$BoundFuncDesc@VAnimator@RBX@@$$A6AXM@Z$0A@V?$basic_string@DU?$char_traits@D@std@@V?$allocator@D@2@@std@@$00@Reflection@RBX@@";
    slots.push(image.class(step)? + 2 * 8);
    slots.sort_unstable();
    slots.dedup();
    Ok(slots)
}

fn plugin_mouse(image: &Image, lock: &[Instruction]) -> Result<[u32; 6]> {
    // Both reflected Plugin methods first ask the same manager for this DM's
    // active Plugin. Tool also registers a Deactivate, with a different callee.
    let registration = image.user("IsActivatedWithExclusiveMouse")?;
    let exclusive = image.lea_into(registration, Register::RAX)?;
    let body = image.decode(exclusive)?;
    let query_pos = body
        .windows(3)
        .enumerate()
        .position(|(n, w)| {
            // The active plugin can be saved across destruction of the DataModel reference.
            let saved = w[2].mnemonic() == Mnemonic::Mov
                && w[2].op1_register() == Register::RAX
                && w[2].op0_kind() == OpKind::Register;
            let (result, at) = if saved {
                (w[2].op0_register(), n + 3)
            } else {
                (Register::RAX, n + 2)
            };
            w[0].code() == Code::Mov_r64_rm64
                && w[0].op0_register() == Register::RCX
                && w[1].is_call_near()
                && body[at..]
                    .iter()
                    .find(|i| i.op0_register() == result)
                    .is_some_and(|i| {
                        i.mnemonic() == Mnemonic::Cmp && i.op1_register() == w[0].memory_base()
                    })
        })
        .context("PluginManager active plugin lookup")?;
    let query = &body[query_pos..query_pos + 3];
    let manager = query[0].memory_displacement64() as u32;
    let active = query[1].near_branch_target() as u32;
    let stack = body[..query_pos]
        .iter()
        .rev()
        .find(|i| {
            i.code() == Code::Mov_r64_rm64
                && i.op0_register() == Register::RDX
                && i.memory_base() == Register::RSP
        })
        .context("Plugin DataModel argument")?
        .memory_displacement64();
    let dm = body
        .windows(2)
        .find(|w| {
            w[0].code() == Code::Mov_r64_rm64
                && w[0].memory_base() == query[0].memory_base()
                && w[1].code() == Code::Mov_rm64_r64
                && w[1].memory_base() == Register::RSP
                && w[1].memory_displacement64() == stack
                && w[1].op1_register() == w[0].op0_register()
        })
        .context("Plugin DataModel pointer")?[0]
        .memory_displacement64() as u32;
    let flag = body
        .iter()
        .find(|i| i.code() == Code::Movzx_r32_rm8 && i.memory_base() == query[0].memory_base())
        .context("Plugin exclusive mouse flag")?
        .memory_displacement64() as u32;
    let deactivate = (image.users("Deactivate")?)
        .iter()
        .filter_map(|&f| image.lea_into(f, Register::RAX).ok())
        .find(|&f| image.nth_call(f, 0).ok() == Some(active))
        .context("Plugin.Deactivate")?;

    // The parent-lock diagnostic prints GetFullName(). Its length pass adds
    // each ancestor's Name.size() before walking to the parent.
    let slot = lock
        .iter()
        .rev()
        .find(|i| i.code() == Code::Call_rm64 && i.memory_base() == Register::RAX)
        .context("GetFullName slot")?
        .memory_displacement64() as u32;
    let table = image.class(".?AVPlugin@RBX@@")?;
    let full = (*image.pe.derva::<u64>(table + slot)? - image.base) as u32;
    let append = image.nth_call(full, 1)?;
    let code = image.whole(append)?;
    let name = code
        .windows(3)
        .find(|w| {
            w[0].code() == Code::Mov_r64_rm64
                && w[1].code() == Code::Mov_r64_rm64
                && w[1].memory_base() == w[0].op0_register()
                && w[1].memory_displacement64() == 16
                && w[2].mnemonic() == Mnemonic::Add
                && w[2].op0_register() == w[1].op0_register()
        })
        .context("Instance name in GetFullName")?[0]
        .memory_displacement64() as u32;
    Ok([manager, dm, active, flag, deactivate, name])
}

/// InsertObjectProxyModel::setSourceModel casts to InsertObjectModel, then recalculates unpreferred
/// items and favorites, in that order. The first pass asks whether each instance can be added to
/// the current parent.
fn can_add_child(image: &Image) -> Result<(u32, String)> {
    let casts = image.users_of(image.text(".?AVInsertObjectModel@@")? - 16)?;
    let [source] = casts[..] else {
        bail!("expected a single cast to InsertObjectModel");
    };
    let recompute = image.nth_call(source, 1)?;
    let code = image.whole(recompute)?;
    let mut checks = code.windows(3).filter(|w| {
        w[0].code() == Code::Mov_r8_imm8
            && w[0].op0_register() == Register::R8L
            && w[0].immediate8() == 1
            && w[1].code() == Code::Call_rel32_64
            && w[2].code() == Code::Test_rm8_r8
            && w[2].op0_register() == Register::AL
            && w[2].op1_register() == Register::AL
    });
    let check = checks
        .next()
        .context("missing InsertObjectModel parent check")?[1]
        .near_branch_target() as u32;
    ensure!(
        checks.next().is_none(),
        "ambiguous InsertObjectModel parent check"
    );
    let queries = image.decode(check)?.into_iter().filter(|i| {
        i.code() == Code::Call_rm64
            && i.op0_kind() == OpKind::Memory
            && !i.is_ip_rel_memory_operand()
    });
    ensure!(
        queries.count() == 4,
        "expected the two parent and two child compatibility tests"
    );
    let rule = format!("InsertObjectModel {recompute:#x} tests (parent, candidate, true)");
    Ok((check, rule))
}

/// A part the editor can do without. `holes` finds the ones that are missing.
fn without<T>(part: &str, found: Result<T>) -> Option<T> {
    found
        .inspect_err(|e| eprintln!("renium-prep: no {part}: {e:#}"))
        .ok()
}

/// The names of what `derive` did not find: everything it finds is more than zero.
pub fn holes(found: &Rules) -> Result<Vec<String>> {
    let mut out = rule_holes(found)?;
    out.extend(fixes::missing(&found.1.fixed));
    Ok(out)
}

fn rule_holes(found: &Rules) -> Result<Vec<String>> {
    /// Whether anything was found; if not, the whole is one hole.
    fn look(at: &Value, path: &str, out: &mut Vec<String>) -> bool {
        let from = out.len();
        let mut any = |parts: &mut dyn Iterator<Item = (String, &Value)>| {
            parts.fold(false, |any, (path, v)| look(v, &path, out) | any)
        };
        let found = match at {
            Value::Object(map) => any(&mut (map.iter()).filter(|(k, _)| *k != "rules").map(
                |(k, v)| match path.contains('.') {
                    true => (path.into(), v),
                    false => (format!("{path}.{k}"), v),
                },
            )),
            Value::Array(list) => any(&mut list.iter().map(|v| (path.into(), v))),
            v => !v.is_null() && v.as_u64() != Some(0),
        };
        if !found {
            out.truncate(from);
            out.push(path.into());
        }
        found
    }
    let (luau, render, auth, net, widgets) = found;
    let api = |name: &&str| luau.api.get(*name).is_none_or(is_none);
    let mut out: Vec<String> = (EXTRAS.into_iter().filter(api))
        .chain(needed(found))
        .map(str::to_owned)
        .collect();
    for (name, part) in [
        ("luau", serde_json::to_value(luau)?),
        ("render", serde_json::to_value(render)?),
        ("auth", serde_json::to_value(auth)?),
        ("net", serde_json::to_value(net)?),
        ("widgets", serde_json::to_value(widgets)?),
    ] {
        look(&part, name, &mut out);
    }
    if render.profiler.label != 0 && render.profiler.idle.is_none() {
        out.push("render.profiler.idle".into());
    }
    out.dedup();
    Ok(out)
}

/// What `derive` puts beside Luau's own functions, when it finds them.
const EXTRAS: [&str; 8] = [
    "DataModel::instance",
    "DataModel::lock",
    "DataModel::unlock",
    "Instance::canAddChild",
    "InsertObjectUtils::defaults",
    "DebugDisableOptimizedBytecode",
    "level without optimization",
    "ScriptContext::reload",
];

/// `ScriptContext`'s reload of a ModuleScript. Its text is in what runs in each of the context's VMs.
/// Of the loops over them one calls the others. Above it is what alone calls it, up to the method
/// that others call.
fn reload(image: &Image) -> Result<u32> {
    let each = image.user("Not enough stack space to reload module script")?;
    let loops = image.callers(each)?;
    let above = |f: &u32| {
        let calls = image.calls(*f).unwrap_or_default();
        loops
            .iter()
            .all(|other| other == f || calls.contains(other))
    };
    let mut f = (loops.iter().copied().find(above)).context("no loop over the VMs")?;
    while let [by] = image.callers(f)?[..] {
        f = by;
    }
    Ok(f)
}

/// How Studio's windows hold a DataModel that others step: `lock(&held, dm, write)`,
/// `unlock(&held)`, and how far into a DataModel its Instance lies. A function that waits for the
/// DataModel has the text. Its caller is a scope's constructor, followed by the destructor, and
/// `lock` is the caller of that which takes a plain pointer: it calls nothing else but the throw
/// for a dead object, and steps back from the Instance to the DataModel.
fn hold(image: &Image) -> Result<[u32; 3]> {
    let told = image.users("Attempting to lock a DataModel within a blockingCall")?;
    let scopes = image.scan(&told, Mnemonic::Call)?.concat();
    let callers = image.scan(&scopes, Mnemonic::Call)?;
    let back = |f: u32| {
        let calls = image.calls(f).is_ok_and(|c| c.len() == 2);
        (image.whole(f).ok()?.iter())
            .map(|i| (i, (i.memory_displacement64() as i64).wrapping_neg()))
            .find(|(i, back)| {
                calls
                    && i.mnemonic() == Mnemonic::Lea
                    && !matches!(i.memory_base(), Register::RBP | Register::RSP)
                    && (0x100..0x1000).contains(back)
            })
            .map(|(_, back)| back as u32)
    };
    let found: Vec<[u32; 3]> = (scopes.iter().zip(callers))
        .flat_map(|(&scope, by)| by.into_iter().map(move |f| (scope, f)))
        .filter_map(|(scope, f)| Some([scope, f, back(f)?]))
        .collect();
    let [[scope, lock, instance]] = found[..] else {
        bail!("{found:x?} take a plain pointer");
    };
    let table = image.pe.exception()?.image();
    let next = table.partition_point(|f| f.BeginAddress <= scope);
    let unlock = table.get(next).context("nothing follows")?.BeginAddress;
    let pair = |f: &u32| image.calls(*f).is_ok_and(|c| c.contains(&unlock));
    ensure!(
        image.callers(lock)?.iter().any(pair),
        "no caller of {lock:#x} ends with {unlock:#x}"
    );
    Ok([lock, unlock, instance])
}

/// require refuses a module by the identity of its thread: `call A(L)`, then
/// `movups xmm, [rax+D]; movsd xmm, [rax+D+16]`, where A is `mov rax, [rcx+N]; ret`. Until
/// 0.746 it was 8 bytes longer, with a second `movups`.
fn identity(image: &Image) -> Result<[u32; 3]> {
    let refuse = image.user("Cannot require a non-RobloxScript module from a RobloxScript")?;
    image
        .whole(refuse)?
        .iter()
        .filter(|i| i.is_call_near())
        .find_map(|i| {
            image
                .decode(i.near_branch_target() as u32)
                .ok()?
                .windows(3)
                .find_map(|w| {
                    let at = w[1].memory_displacement64() as u32;
                    let bytes = match w[2].mnemonic() {
                        Mnemonic::Movsd => 24,
                        Mnemonic::Movups => 32,
                        _ => return None,
                    };
                    let read = w[0].is_call_near()
                        && w[1].mnemonic() == Mnemonic::Movups
                        && w[1].memory_base() == Register::RAX
                        && w[2].memory_base() == Register::RAX
                        && w[2].memory_displacement64() as u32 == at + 16;
                    let [data, ret, ..] = image.decode(w[0].near_branch_target() as u32).ok()?[..]
                    else {
                        return None;
                    };
                    (read
                        && data.mnemonic() == Mnemonic::Mov
                        && data.op0_register() == Register::RAX
                        && data.memory_base() == Register::RCX
                        && ret.mnemonic() == Mnemonic::Ret)
                        .then_some([data.memory_displacement64() as u32, at, bytes])
                })
        })
        .context("require reads no identity")
}

/// The table for this Studio, checked against `older` ones. For `compare`,
/// how well the existing table matches the rules.
pub fn known(bytes: &[u8], older: &[&[u8]], more: &[String]) -> Result<Vec<u8>> {
    let image = Image::new(PeFile::from_bytes(bytes)?)?;
    let _ = image.seen.set(Default::default());
    let rules = by_rules(&image)?;
    let mut all = as_json(&rules)?;
    if more == ["compare"] {
        return Ok(image.compare(&all).into_bytes());
    }
    let number = |s: &str| u32::from_str_radix(s.trim_start_matches("0x"), 16);
    all["fixed"] = image.reference_sites(bytes, &rules)?;
    let more = more.iter().map(|m| -> Result<_> {
        let (name, at) = m.split_once('=').context("NAME=RVA:BYTES")?;
        let (at, bytes) = at.split_once(':').context("NAME=RVA:BYTES")?;
        Ok((name.to_owned(), number(at)?, number(bytes)?))
    });
    image.write_known(&all, older, &more.collect::<Result<Vec<_>>>()?)
}

type Rules = (Luau, Render, Auth, Net, Widgets);

const PARTS: [&str; 5] = ["luau", "render", "auth", "net", "widgets"];

/// What a release can do without is not in the manifest, and `holes` misses nothing.
fn is_none(at: &u32) -> bool {
    *at == 0
}

/// The rules as the manifest has them.
fn as_json(rules: &Rules) -> Result<Value> {
    let Value::Array(parts) = serde_json::to_value(rules)? else {
        bail!("the rules are no list");
    };
    Ok(Value::Object(
        PARTS.map(str::to_owned).into_iter().zip(parts).collect(),
    ))
}

pub fn derive(bytes: &[u8]) -> Result<Rules> {
    let image = Image::new(PeFile::from_bytes(bytes)?)?;
    let mut rules = by_rules(&image)?;
    if !rule_holes(&rules)?.is_empty() {
        let mut all = as_json(&rules)?;
        image.fill(&mut all);
        let parts = PARTS.map(|part| all[part].take());
        rules = serde_json::from_value(Value::Array(parts.into()))?;
    }
    rules.1.fixed = image.fixed(&rules);
    if let Some(text) = rules.0.place_text.take() {
        rules.0.place_text = without("text writer", text_arguments(&image, text));
    }
    let missing = needed(&rules);
    ensure!(missing.is_empty(), "not found: {}", missing.join(", "));
    rules.0.api.retain(|_, at| *at != 0);
    Ok(rules)
}

/// What nothing of ours works without, as far as it was not found.
fn needed((luau, render, ..): &Rules) -> Vec<&str> {
    let api = (luau.api.iter())
        .map(|(name, at)| (name.as_str(), *at))
        .filter(|(name, _)| !EXTRAS.contains(name));
    let rest = [
        ("Luau's global state", luau.global_offset),
        ("context of a thread", luau.context),
        ("RobloxScript check of loadstring", luau.context_flags),
        ("RobloxScript check of loadstring", luau.context_bit),
        ("identity of a thread", luau.identity[0]),
        ("identity of a thread", luau.identity[1]),
        ("event of a new picture", render.update_event_type),
        ("require", luau.require),
        ("what leads to require", luau.require_slot),
    ];
    (api.chain(rest).filter(|(_, at)| *at == 0))
        .map(|(name, _)| name)
        .collect()
}

fn by_rules(image: &Image) -> Result<Rules> {
    let mut d = Derivation {
        image,
        api: BTreeMap::new(),
        rules: Vec::new(),
    };
    d.calls(
        BASE,
        "type",
        &[(0, "luaL_checkany"), (1, "lua_type"), (3, "lua_pushstring")],
    );
    d.calls(
        BASE,
        "select",
        &[
            (0, "lua_gettop"),
            (1, "lua_type"),
            (2, "lua_tolstring"),
            (3, "lua_pushinteger"),
        ],
    );
    d.calls(BASE, "gcinfo", &[(0, "lua_gc"), (1, "lua_pushinteger")]);
    d.calls(
        BASE,
        "assert",
        &[(0, "luaL_checkany"), (1, "lua_toboolean")],
    );
    d.calls(
        BASE,
        "rawequal",
        &[(0, "luaL_checkany"), (3, "lua_pushboolean")],
    );
    d.calls(
        BASE,
        "rawget",
        &[(0, "luaL_checktype"), (2, "lua_settop"), (3, "lua_rawget")],
    );
    d.calls(
        BASE,
        "rawset",
        &[(0, "luaL_checktype"), (3, "lua_settop"), (4, "lua_rawset")],
    );
    d.calls(
        BASE,
        "next",
        &[
            (0, "luaL_checktype"),
            (1, "lua_settop"),
            (2, "lua_next"),
            (3, "lua_pushnil"),
        ],
    );
    d.calls(
        BASE,
        "tonumber",
        &[(1, "lua_tonumberx"), (2, "lua_pushnumber")],
    );
    d.calls(MATH, "abs", &[(1, "lua_pushnumber")]);
    d.calls(
        TABLE,
        "foreachi",
        &[
            (0, "luaL_checktype"),
            (2, "lua_objlen"),
            (3, "lua_pushvalue"),
            (4, "lua_pushinteger"),
            (5, "lua_rawgeti"),
            (6, "lua_call"),
            (7, "lua_type"),
            (8, "lua_settop"),
        ],
    );
    d.calls(TABLE, "pack", &[(0, "lua_gettop"), (1, "lua_createtable")]);
    d.calls(
        COROUTINE,
        "create",
        &[
            (0, "luaL_checktype"),
            (1, "lua_newthread"),
            (2, "lua_xpush"),
        ],
    );
    d.calls(
        COROUTINE,
        "wrap",
        &[
            (1, "lua_newthread"),
            (2, "lua_xpush"),
            (3, "lua_pushcclosurek"),
        ],
    );

    // luaopen_base: lua_pushvalue(L, LUA_GLOBALSINDEX); lua_setglobal(L, "_G");
    // luaL_register(L, "_G", base_funcs); lua_pushliteral(L, "Luau"); ...
    let base = image.array(BASE)?.rva;
    if let Some((check, rule)) = without("parent check for Insert Object", can_add_child(image)) {
        d.put("Instance::canAddChild", check, rule);
    }
    // InsertObjectUtils::InsertObject names its step "Insert %s" and first gives the new object
    // the sizes and colors of its class: a SpawnLocation its decal, a label 200 by 50.
    let texts = ["rbxasset://textures/SpawnLocation.png", "Insert %s"];
    let [defaults, inserts] = texts.map(|text| image.users(text).unwrap_or_default());
    for f in inserts {
        let code = image.whole(f).unwrap_or_default();
        for &g in &defaults {
            if code
                .iter()
                .any(|i| i.is_call_near() && i.near_branch_target() == u64::from(g))
            {
                let rule = format!("loads SpawnLocation.png, called by {f:#x} (\"Insert %s\")");
                d.put("InsertObjectUtils::defaults", g, rule);
            }
        }
    }
    let name = "DebugDisableOptimizedBytecode";
    if let Ok(value) = flag(image, name) {
        d.put(name, value, "the flag of that name".into());
    }
    // A script's compiler has `mov r32, 1`, which becomes 2 while that flag is off. The debugger
    // evaluates a watch with it.
    if let Some(&flag) = d.api.get("DebugDisableOptimizedBytecode") {
        for f in image.users("*** Value not found ***").unwrap_or_default() {
            for g in image.calls(f).unwrap_or_default() {
                let code = image.whole(g).unwrap_or_default();
                let read = |i: &Instruction| {
                    i.mnemonic() == Mnemonic::Cmp
                        && i.is_ip_rel_memory_operand()
                        && i.ip_rel_memory_address() == u64::from(flag)
                };
                let one =
                    |i: &&Instruction| i.code() == Code::Mov_r32_imm32 && i.immediate32() == 1;
                if let Some(at) = code.iter().position(read)
                    && let Some(level) = code[..at].iter().rfind(one)
                {
                    let rule = format!("the 1 of the compiler {g:#x}, called by {f:#x}");
                    d.put(
                        "level without optimization",
                        level.next_ip() as u32 - 4,
                        rule,
                    );
                }
            }
        }
    }
    if let Some(f) = without("reload of a module", reload(image)) {
        let rule = "above the text for too little stack".into();
        d.put("ScriptContext::reload", f, rule);
    }
    if let Some([lock, unlock, instance]) = without("lock of a DataModel", hold(image)) {
        let rule = format!("takes the DataModel, an Instance {instance:#x} into it");
        d.put("DataModel::lock", lock, rule);
        d.put("DataModel::unlock", unlock, "follows what it calls".into());
        d.put("DataModel::instance", instance, "the step back".into());
    }
    let identity = without("identity of a thread", identity(image)).unwrap_or_default();
    d.rules.push(format!(
        "identity = {} bytes at [[L+{:#x}]+{:#x}], copied by a call of the function raising \
         \"Cannot require a non-RobloxScript module from a RobloxScript\"",
        identity[2], identity[0], identity[1]
    ));
    let thread_script = without("script of a thread", thread_script(image));
    d.rules.push(format!(
        "a thread's script {thread_script:x?} in the same data"
    ));
    let store = without("store of the color picker", name_store(image));
    let opens = image.users_of(base).and_then(|f| match f[..] {
        [f] => Ok(f),
        _ => bail!("{} functions reference the base library", f.len()),
    });
    let register = (opens.as_ref().ok()).and_then(|f| image.nth_call(*f, 2).ok());
    d.calls_of(
        "luaopen_base",
        opens,
        &[
            (0, "lua_pushvalue"),
            (1, "lua_setfield"),
            (3, "lua_pushlstring"),
        ],
    );
    // luaL_register: luaL_findtable(_LOADED); lua_getfield(L, -1, libname); ...
    d.calls_of(
        "luaL_register, luaopen_base's call #2,",
        register.context("no such call"),
        &[(1, "lua_getfield"), (2, "lua_type"), (3, "lua_settop")],
    );

    // coroutine.wrap pushes auxwrap, which tail-calls auxresume:
    // lua_costatus, lua_checkstack, lua_xmove, lua_resume.
    let resume = || {
        let wrap = image.function(COROUTINE, "wrap")?;
        let auxresume = image.tail_jump(image.lea_into(wrap, Register::RDX)?)?;
        // lua_resume starts with the status check that reports a non-suspended coroutine.
        let checks = image.users("cannot resume non-suspended coroutine")?;
        let reports = |f: &u32| {
            image
                .nth_call(*f, 0)
                .is_ok_and(|check| checks.contains(&check))
        };
        (image.calls(auxresume)?.into_iter())
            .find(reports)
            .context("coroutine.wrap calls no lua_resume")
    };
    d.put(
        "lua_resume",
        without("lua_resume", resume()).unwrap_or(0),
        "called by auxresume (tail of auxwrap pushed by coroutine.wrap), its call #0 references \"cannot resume non-suspended coroutine\"".into(),
    );

    // lua_newthread loads L->global first: mov reg, [rcx+disp8].
    let newthread = d.api["lua_newthread"];
    let first = || {
        (image.decode(newthread)?.iter())
            .find(|i| {
                i.code() == Code::Mov_r64_rm64
                    && i.memory_base() == Register::RCX
                    && i.memory_index() == Register::None
                    && i.memory_displacement64() <= 0x100
            })
            .map(|i| i.memory_displacement64() as u32)
            .context("lua_newthread does not load from L")
    };
    let global_offset = without("Luau's global state", first()).unwrap_or(0);
    d.rules.push(format!(
        "global_offset = first load from L in lua_newthread -> {global_offset:#x}"
    ));

    let new_page = without("Luau page allocator", new_page(image, newthread));
    let own_work = without(
        "list of sleeping threads",
        (image.function(ENGINE, "wait")).and_then(|wait| own_work(image, wait, newthread)),
    );
    d.rules.push(format!(
        "sleeping threads, playing tweens and Luau's interrupt {own_work:x?}"
    ));
    let draws = without("methods that draw", draws(image)).unwrap_or_default();
    d.rules
        .push(format!("slots of methods that draw {draws:x?}"));
    let log = without("lines while they are printed", log(image));
    d.rules.push(format!("LogService's listener {log:x?}"));
    let cancel = without("way to cancel a place that loads", cancel(image));
    d.rules.push(format!(
        "the loading dialog's manager and its cancel {cancel:x?}"
    ));
    let gui_id = without("ids of plugin panels", gui_id(image));
    d.rules.push(format!("PluginGui's id {gui_id:x?}"));
    let unsaved = without("changes that only Studio knows of", unsaved(image));
    d.rules
        .push(format!("DataModel's mark of unsaved changes {unsaved:x?}"));
    let unsaved_by = unsaved
        .and_then(|at| without("changes that Studio makes by itself", unsaved_by(image, at)));
    d.rules
        .push(format!("its setter and who else calls it {unsaved_by:x?}"));
    let attributes =
        unsaved_by.and_then(|[set, ..]| without("edits to attributes", attributes(image, set)));
    d.rules.push(format!("attribute changes {attributes:x?}"));
    let reparent = attributes
        .and_then(|[.., parent]| without("moves out of the saved tree", reparent(image, parent)));
    d.rules.push(format!("changes of parent {reparent:x?}"));
    let saver = without("saving while Studio writes a recovery copy", saver(image));
    d.rules.push(format!("the saver of files {saver:x?}"));
    let server_test = without(
        "end of a test whose server has no place",
        server_test(image),
    );
    d.rules
        .push(format!("the start of a server test {server_test:x?}"));
    let place_text = without("quick way to write a place as text", place_text(image));
    d.rules.push(format!("places as text {place_text:x?}"));
    let due_threads = without("ending the scripts that hold up a Stop", due_threads(image));
    d.rules
        .push(format!("the due threads of a step {due_threads:x?}"));
    let leaving = without(
        "the last scripts for a player who leaves",
        leaving(image, newthread, d.api["lua_resume"]),
    );
    d.rules.push(format!(
        "who hears of threads, and their status {leaving:x?}"
    ));
    let hang_monitor = without(
        "the end of the monitors of long scripts",
        hang_monitor(image),
    );
    d.rules
        .push(format!("the monitors of long scripts {hang_monitor:x?}"));
    let selection_colors = without("the selection's colors", selection_colors(image));
    d.rules.push(format!(
        "SelectionColorController's step {selection_colors:x?}"
    ));
    let fonts = without("fonts without a picture", fonts(image));
    d.rules.push(format!("the engine's fonts {fonts:x?}"));

    let engine = image.array(ENGINE)?;
    let index = engine
        .entries
        .iter()
        .position(|(n, _)| *n == "require")
        .unwrap();
    let require = engine.entries[index].1;
    let require_slot = engine.rva + 16 * index as u32 + 8;
    d.rules.push(format!(
        "require_slot = engine globals array {:#x} entry #{index} -> {require_slot:#x} holding {require:#x}",
        engine.rva
    ));
    // loadstring: `ctx = call #0(L)`, then `movzx eax, byte [ctx+D]; shr al, N; test al, 1;
    // jne E` where E loads the "not available in RobloxScript context" message.
    let loadstring = (engine.entries.iter())
        .find(|(n, _)| *n == "loadstring")
        .context("engine globals lack loadstring")?
        .1;
    let context = without("context of a thread", image.nth_call(loadstring, 0)).unwrap_or(0);
    // Error paths can end with int3 before the rest of the checks in this function.
    let code = image.whole(loadstring).unwrap_or_default();
    // The message an error path loads first; it may lie outside the main unwind range.
    let message = |at: u32| -> Option<&str> {
        let bytes = image.pe.derva_slice::<u8>(at, 16).ok()?;
        let msg = Decoder::with_ip(64, bytes, at.into(), DecoderOptions::NONE).decode();
        image
            .pe
            .derva_c_str(msg.ip_rel_memory_address() as u32)
            .ok()?
            .to_str()
            .ok()
    };
    let check = code
        .windows(4)
        .find_map(|w| {
            let ok = w[0].mnemonic() == Mnemonic::Movzx
                && w[0].memory_base() != Register::None
                && w[1].mnemonic() == Mnemonic::Shr
                && w[2].mnemonic() == Mnemonic::Test
                && w[3].mnemonic() == Mnemonic::Jne;
            let text = message(w[3].near_branch_target() as u32)?;
            (ok && text.contains("RobloxScript context")).then(|| {
                (
                    w[0].memory_displacement64() as u32,
                    w[1].immediate8() as u32,
                )
            })
        })
        .context("loadstring has no RobloxScript context check");
    let (flags, bit) = without("RobloxScript check of loadstring", check).unwrap_or_default();
    d.rules.push(format!(
        "loadstring = engine globals entry {loadstring:#x}; context = its call #0 {context:#x}; \
         RobloxScript check = bit {bit} of byte [context+{flags:#x}], branching to the \
         \"not available in RobloxScript context\" message"
    ));
    // `cmp byte [service+G], 0; je E`, where E loads exactly "loadstring() is not available".
    let gate = code
        .windows(2)
        .find_map(|w| {
            (w[0].mnemonic() == Mnemonic::Cmp
                && w[0].memory_size() == MemorySize::UInt8
                && w[0].memory_base() != Register::None
                && w[0].op1_kind() == OpKind::Immediate8
                && w[0].immediate8() == 0
                && w[1].mnemonic() == Mnemonic::Je
                && message(w[1].near_branch_target() as u32)? == "loadstring() is not available")
                .then(|| w[0].memory_displacement64() as u32)
        })
        .context("loadstring has no LoadStringEnabled check");
    let gate = without("LoadStringEnabled check of loadstring", gate).unwrap_or(0);
    d.rules.push(format!(
        "loadstring_gate = byte [service+{gate:#x}] that loadstring compares with 0 before \
         branching to \"loadstring() is not available\""
    ));
    // A client instead must pass `call A(dm); test al, al; je E`, A being `call D; ..
    // cmp dword [rax+F], V; jne`, where D maps an instance to its DataModel by
    // `lea rax, [root-B]`: the dword lies F-B past the DataModel's instance pointer.
    let client = code
        .windows(3)
        .filter(|w| {
            w[0].mnemonic() == Mnemonic::Call
                && w[1].mnemonic() == Mnemonic::Test
                && w[2].mnemonic() == Mnemonic::Je
                && message(w[2].near_branch_target() as u32)
                    == Some("loadstring() is not available")
        })
        .find_map(|w| {
            let accessor = w[0].near_branch_target() as u32;
            let cmp = image.decode(accessor).ok()?.into_iter().find(|i| {
                i.mnemonic() == Mnemonic::Cmp
                    && i.memory_size() == MemorySize::UInt32
                    && i.memory_base() == Register::RAX
                    && matches!(i.op1_kind(), OpKind::Immediate8to32 | OpKind::Immediate32)
            })?;
            let root = image.pieces(image.nth_call(accessor, 0).ok()?).ok()?;
            let root = root.iter().find(|i| {
                i.mnemonic() == Mnemonic::Lea
                    && i.op0_register() == Register::RAX
                    && (i.memory_displacement64() as i64) < 0
            })?;
            Some((
                cmp.memory_displacement64()
                    .wrapping_add(root.memory_displacement64()) as u32,
                cmp.immediate(1) as u32,
            ))
        })
        .context("loadstring has no client DataModel check");
    let (client_gate, client_allow) =
        without("client check of loadstring", client).unwrap_or_default();
    d.rules.push(format!(
        "client_gate = dword [DataModel instance+{client_gate:#x}] that a client's loadstring \
         requires to equal {client_allow} before \"loadstring() is not available\""
    ));
    // The one function raising "The Parent property of %s is locked" tests the lock bit before
    // it loads the message; every bit-0 byte test there must read that one byte.
    let lock = || {
        let text = "The Parent property of %s is locked";
        let literal = u64::from(image.text(text)?);
        let mut code = image.whole(image.user(text)?)?;
        let raise = (code.iter())
            .position(|i| i.is_ip_rel_memory_operand() && i.ip_rel_memory_address() == literal)
            .context("the Parent lock error's function does not load it")?;
        code.truncate(raise);
        Ok(code)
    };
    let lock = without("error for a locked Parent", lock()).unwrap_or_default();
    let plugin_mouse = without("exclusive mouse of plugins", plugin_mouse(image, &lock));
    d.rules.push(format!("Plugin.IsActivatedWithExclusiveMouse manager, lookup, flag, Deactivate and GetFullName name {plugin_mouse:x?}"));
    let mut tests: Vec<_> = (lock.iter())
        .filter(|i| {
            i.mnemonic() == Mnemonic::Test
                && i.memory_size() == MemorySize::UInt8
                && i.memory_base() != Register::None
                && i.op1_kind() == OpKind::Immediate8
                && i.immediate8() == 1
        })
        .map(|i| i.memory_displacement64() as u32)
        .collect();
    tests.dedup();
    let parent_lock = match tests[..] {
        [at] => Ok(at),
        _ => Err(anyhow::anyhow!(
            "the Parent lock error follows tests of {tests:x?}"
        )),
    };
    let parent_lock = without("lock of a Parent", parent_lock).unwrap_or(0);
    d.rules.push(format!(
        "parent_lock = bit 0 of byte [instance+{parent_lock:#x}], the only byte tested before \
         the one function raising \"The Parent property of %s is locked\" loads it"
    ));
    // lua_topointer: luaL_tolstring formats other values as "%s: 0x%016llx" with the pointer
    // in r9, copied from the register that took the result of the call before it.
    let topointer = || {
        let literal = image.text("%s: 0x%016llx")?;
        let functions = image.users_of(literal)?;
        ensure!(
            functions.len() == 1,
            "{} functions format pointers",
            functions.len()
        );
        let tolstring = image.decode(functions[0])?;
        let lea = tolstring
            .iter()
            .position(|i| {
                i.is_ip_rel_memory_operand() && i.ip_rel_memory_address() == u64::from(literal)
            })
            .context("pointer format not loaded")?;
        let held = tolstring[..lea]
            .iter()
            .rev()
            .find(|i| i.mnemonic() == Mnemonic::Mov && i.op0_register() == Register::R9)
            .map(|i| i.op1_register())
            .context("pointer argument not set")?;
        let copy = tolstring[..lea]
            .iter()
            .rposition(|i| {
                i.mnemonic() == Mnemonic::Mov
                    && i.op0_register() == held
                    && i.op1_register() == Register::RAX
            })
            .context("pointer not taken from a call")?;
        let is_call = |i: &Instruction| {
            i.mnemonic() == Mnemonic::Call && i.op0_kind() == OpKind::NearBranch64
        };
        let mut at = tolstring[..copy]
            .iter()
            .rposition(is_call)
            .context("no call before the pointer")?;
        // A build that encodes pointers passes lua_topointer's result (rax -> rdx) to the encoder.
        if let Some(prior) = tolstring[..at].iter().rposition(is_call)
            && tolstring[prior + 1..at].iter().any(|i| {
                i.mnemonic() == Mnemonic::Mov
                    && i.op0_register() == Register::RDX
                    && i.op1_register() == Register::RAX
            })
        {
            at = prior;
        }
        Ok(tolstring[at].near_branch_target() as u32)
    };
    d.put(
        "lua_topointer",
        without("lua_topointer", topointer()).unwrap_or(0),
        "call whose result (encoded, if the build encodes) becomes r9 of the \"%s: 0x%016llx\" format".into(),
    );
    let rules = &mut d.rules;
    let members = without("list of properties", members(image, rules));
    let language = without("Luau language server", language_server(image));
    if let Some(l) = &language {
        rules.push(format!(
            "language = the vftable of LuauLSPServer, by RTTI and its trace texts -> {:#x}, held at {:#x} of its service, made in {:#x} after asking for the kind of its DataModel at {:#x?}, its place, types and checker at {:#x?}, the message of its editor at {:#x}; {:#x} checks the changed scripts for {:#x}, {:#x} marks one, at {:#x?}",
            l.vftable, l.server, l.maker, l.kinds, l.fields, l.greeting, l.analyze.0, l.all, l.mark, l.changed
        ));
    }
    let compile = without("compiler", compiler(image, loadstring));
    if let Some((at, n)) = compile {
        rules.push(format!(
            "compile = the first call of loadstring's loader after ldmxcsr -> {at:#x} (+{n}B prologue)"
        ));
    }
    let mut render = render(image, language.map_or(0, |l| l.allocate))?;
    checked_methods(image, &mut render);
    (render.materials, render.pack_shift) =
        without("resuming materials", materials(image, &render)).unwrap_or_default();
    render.event_calls =
        without("events at cleanup", event_calls(image, context)).unwrap_or_default();
    if let Some([change, _]) = reparent {
        render.child_signal = without(
            "parallel ChildAdded",
            child_signal(image, change, render.property_calls[3]),
        )
        .unwrap_or_default();
    }
    if let Some([change, _]) = reparent
        && let Some([.., parent]) = attributes
        && let Some(tree) = &render.patch_tree
        && let Some(way) = saver.as_ref().and_then(|s| s.gives_way.as_ref())
    {
        render.move_calls = without(
            "descendant notifications",
            move_calls(image, change, parent, tree, way.refuse),
        )
        .unwrap_or_default();
    }
    if let Some(m) = without("place of joined parts", moved(image)) {
        render.headless.moved = m;
    }
    if let Some(e) = without("particles", effects(image)) {
        render.headless.effects = e;
    }
    if let Some(p) = without("players that start with their server", players(image)) {
        render.headless.players = p;
    }
    if let Some(p) = without("profiler labels", profiler(image)) {
        render.rules.push(format!(
            "profiler.label = what a waypoint calls with 0x1D, one call on -> {:#x}",
            p.label
        ));
        render.profiler = p;
    }
    if let Some(t) = without("theme from a script", theme(image)) {
        render.rules.push(format!(
            "theme = the function without connections that names RequestThemeChange -> {:#x}",
            t[0]
        ));
        render.theme = t;
    }
    if let Some(stub) = without("owner of a joined place", join_enum(image)) {
        render.rules.push(format!(
            "join_enum = the stub that gets the text of CreatorTypeEnum and a local's address -> {stub:#x}"
        ));
        render.join_enum = stub;
    }
    if let Some(keys) = without("keys of the camera, which moves twice", camera_keys(image)) {
        render.rules.push(format!(
            "camera_keys = what asks below StudioCameraService's step for the arrows and W -> {:#x}",
            keys[0]
        ));
        render.camera_keys = keys;
    }
    if let Some(calls) = without("clock of touch gestures", touch_clock(image)) {
        render.rules.push(format!(
            "touch_clock = what logs a tap and a long press, their caller and what a pan notes a finger's way with ask for the time -> {calls:x?}"
        ));
        render.touch_clock = calls;
    }
    if let Some(calls) = without("access to the User-Agent", user_agent(image)) {
        render.rules.push(format!(
            "user_agent = calls constructing HttpRequest and setting its User-Agent -> {calls:x?}"
        ));
        render.user_agent = calls;
    }
    if let Some(rule) = without("wait for the first counters", start_counters(image)) {
        render.rules.push(format!(
            "start_counters = who lets go of a RobloxTelemetryImpl calls what reads InfluxPointReporterShutdownTimeoutMs -> {rule:x?}"
        ));
        render.start_counters = rule;
    }
    if let Some(rule) = without("answer to the first counters", counters_answered(image)) {
        render.rules.push(format!(
            "counters_answered = what names BatchManager::httpCallback -> {rule:x?}"
        ));
        render.counters_answered = rule;
    }
    if let Some(rule) = without("old collision shapes", shapes(image)) {
        render.rules.push(format!(
            "shapes = what names migrateLegacyConvexDecompDataToV8 and newlyMigratedCount, and what they call -> {rule:x?}"
        ));
        render.shapes = rule;
    }
    if let Some(paint) = without("border of the 3D view", view_border(image)) {
        render.rules.push(format!(
            "view_border = the function with WrapperScrollArea and ViewPortBackground -> {paint:#x}"
        ));
        render.view_border = paint;
    }
    if let Some(push) = without("arguments of a callback", push_arguments(image)) {
        render.rules.push(format!(
            "push_arguments = what the user of \"Script that implemented this callback has been destroyed while calling async callback\" calls and has \"Cannot create enough space in lua stack for bridging value\" -> {push:#x?}"
        ));
        render.push_arguments = push;
    }
    let tasks = (image.user("[FLog::DataModelJobs] Process tasks start"))
        .and_then(|run| Ok([run, prologue(image, run)?.into()]));
    if let Some(tasks) = without("tasks of a place", tasks) {
        render.rules.push(format!(
            "place_tasks = the function with \"[FLog::DataModelJobs] Process tasks start\" -> {tasks:#x?}"
        ));
        render.place_tasks = tasks;
    }
    if let Some(watch) = without("watch for Roblox's own files", file_watch(image)) {
        render.rules.push(format!(
            "file_watch = the 45th virtual function of PatchBundlerFileWatch, and the byte it swaps -> {watch:#x?}"
        ));
        render.file_watch = watch;
    }
    if let Some(build) = without("build of a patch by a save", patch_build(image)) {
        render.rules.push(format!(
            "patch_build = of the callers of what has \"IncrementalPatchBuilder: Cannot copy 'from' null instance\" the one that swaps the byte it reads first, its prologue, and the byte that its only such caller swaps before it -> {build:#x?}"
        ));
        render.patch_build = build;
    }
    if let Some(end) = without("end of a move without parts", move_end(image)) {
        render.rules.push(format!(
            "move_end = of two calls in a row in a user of \"Part must be a Part.\" the first, which the second calls first -> {end:#x?}"
        ));
        render.move_end = end;
    }
    if let Some(found) = without(
        "start of Play without the account's settings",
        settings(image),
    ) {
        render.rules.push(format!(
            "settings = the wait of the step WaitForUserSettingsReady, and what the answer calls last -> {found:x?}"
        ));
        render.settings = found;
    }
    let auth = auth(image);
    let net = net(image);
    let mut widgets = widgets(image);
    widgets.name_store = store;
    widgets.rules.push(format!(
        "INameValueStoreManager from Studio's service container {store:x?}"
    ));
    Ok((
        Luau {
            global_offset,
            require_slot,
            require,
            api: d.api,
            loadstring,
            context,
            context_flags: flags,
            context_bit: bit,
            identity,
            thread_script,
            loadstring_gate: gate,
            client_gate,
            client_allow,
            parent_lock,
            plugin_mouse,
            own_work,
            new_page: new_page.map(|(at, n, _)| (at, n)),
            thread_classes: new_page.and_then(|(_, _, classes)| classes),
            draws,
            members,
            language,
            compile,
            log,
            cancel,
            gui_id,
            unsaved,
            unsaved_by,
            insertion_hash: without("the insertion hash at save", image.range("InsertionHash")),
            serialize_place: without(
                "Studio's place serializer",
                image.range("DebugSimulateSerializeDataModelException"),
            ),
            attributes,
            reparent,
            saver,
            server_test,
            place_text,
            due_threads,
            leaving,
            hang_monitor,
            selection_colors,
            fonts,
            rules: d.rules,
        },
        render,
        auth,
        net,
        widgets,
    ))
}
