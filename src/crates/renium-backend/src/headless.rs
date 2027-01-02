//! The engine without a renderer, given one only while frames are wanted (docs/HEADLESS.md).
//!
//! `RENIUM_HEADLESS=<width>x<height>` turns it on; Play's own processes inherit it. Studio's one
//! view factory then returns a stand-in: an object with the view's virtual methods that draws
//! nothing. The engine's frame handler still runs the render step with it, so PreRender,
//! RenderStepped, BindToRenderStep and the cameras go on, and no graphics device exists.
//!
//! For a frame, the real view takes the stand-in's place and Studio's scheduler rebuilds its
//! renderer on it, through the same suppression Studio uses around dialogs. `KEEP_VIEW` starts
//! with the real view and only leaves out the drawing, to measure the two savings apart.
//!
//! With its windows on, the engine draws as Studio does, and the view's own word that all on it is
//! loaded ends the frames the shell asks for. A capture then copies the view as it is, in its size on
//! the screen, whether it can be seen or not.
use crate::d3d::{Raw, release, slot};
use crate::d3d_tile::{LEAVES_OUT, UNSEEN};
use crate::speed::Speed;
use crate::trace::{self, line};
use crate::worker::code;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex, Once, OnceLock};
use std::time::{Duration, Instant, SystemTime};
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
use windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE;
use windows_sys::Win32::System::Diagnostics::Debug::CONTEXT;
use windows_sys::Win32::System::LibraryLoader::LoadLibraryA;
use windows_sys::Win32::System::Threading::{
    ABOVE_NORMAL_PRIORITY_CLASS, CreateEventA, GetCurrentProcess, GetCurrentThread,
    GetPriorityClass, GetProcessTimes, HIGH_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, OpenEventA,
    SetPriorityClass, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
    THREAD_PRIORITY_BELOW_NORMAL,
};

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Rules {
    view: [u32; METHODS + 1],
    create_view: u32,
    create_view_prologue: u8,
    renderer: u32,
    renderer_prologue: u8,
    #[serde(default)]
    panels: u32,
    #[serde(default)]
    dock_layout: (u32, u8),
    #[serde(default)]
    worn_headset: u32,
    #[serde(default)]
    pose: u32,
    #[serde(default)]
    unworn: [u32; 2],
    #[serde(default)]
    view_services: [u32; 6],
    #[serde(default)]
    lod_data: u32,
    #[serde(default)]
    lighting: [u32; 4],
    #[serde(default)]
    video: [u32; 5],
    make: u32,
    make_prologue: u8,
    construct: u32,
    device_error: u32,
    device_error_prologue: u8,
    #[serde(default)]
    unreleased_adapters: [u32; 2],
    #[serde(default)]
    allocation_time: [u32; 2],
    #[serde(default)]
    looks_refused: u32,
    #[serde(default)]
    bind_refused: u32,
    take_out: u32,
    workspace: u32,
    workspace_of: u32,
    camera_of: u32,
    room: u32,
    room_prologue: u8,
    room_step: u32,
    container_of: u32,
    camera_viewport: u32,
    gui: u32,
    gui_rect: u32,
    insets: u32,
    insets_of: u32,
    camera_base: u32,
    camera_near: u32,
    near: u32,
    screen: u32,
    screen_size: u32,
    #[serde(default)]
    can_write: u32,
    #[serde(default)]
    borrow: [u32; 2],
    shown: u32,
    skip_textures: u32,
    #[serde(default)]
    preload: [u32; 3],
    #[serde(default)]
    preload_failed: [u32; 3],
    #[serde(default)]
    drawn_assets: [[u32; 2]; 2],
    #[serde(default)]
    is_client: u32,
    hide_pointer: u32,
    #[serde(default)]
    view_input: u32,
    quality: u32,
    quality_set: u32,
    #[serde(default)]
    unseen: [u32; 6],
    #[serde(default)]
    insert_object: u32,
    #[serde(default)]
    insert_service: u32,
    #[serde(default)]
    descriptions: [u32; 7],
    #[serde(default)]
    description_field: Option<u32>,
    #[serde(default)]
    typesetter: [u32; 4],
    #[serde(default)]
    fit_font: Option<[u32; 4]>,
    #[serde(default)]
    counters: [u32; 9],
    #[serde(default)]
    scene_counts: [[u32; 2]; 2],
    frame_done: u32,
    loaded: u32,
    texture: u32,
    images: [u32; 2],
    shoot: u32,
    shoot_prologue: u8,
    end_test: u32,
    waits: Waits,
    rays: [u32; 6],
    #[serde(default)]
    reflections: Option<[u32; 2]>,
    clouds: [u32; 5],
    #[serde(default)]
    sky: [u32; 2],
    #[serde(default)]
    light_grid: [u32; 2],
    #[serde(default)]
    atlas_upload: Vec<u32>,
    #[serde(default)]
    dynamic_upload: [u32; 2],
    pieces: u32,
    #[serde(default)]
    terrain: Terrain,
    #[serde(default)]
    render_key: u32,
    #[serde(default)]
    terrain_cells: [u32; 2],
    #[serde(default)]
    terrain_row: u32,
    #[serde(default)]
    terrain_row_exits: Option<[u8; 2]>,
    #[serde(default)]
    terrain_run: u32,
    #[serde(default)]
    terrain_prefetch: u32,
    #[serde(default)]
    light_sleep: (u32, u8, u32, u32),
    #[serde(default)]
    particle_sleep: (u32, u32),
    #[serde(default)]
    legacy_particle_sleep: (u32, u32),
    #[serde(default)]
    gui_tree: [u32; 4],
    #[serde(default)]
    screen_gui: u32,
    #[serde(default)]
    selection: [u32; 10],
    #[serde(default)]
    slides: Vec<u32>,
    #[serde(default)]
    text_measure: u32,
    #[serde(default)]
    cursor_indices: Option<[u32; 2]>,
    #[serde(default)]
    boards: [u32; 21],
    #[serde(default)]
    surfaces: [u32; 20],
    moved: Moved,
    effects: crate::effects::Rules,
    #[serde(default)]
    players: crate::launch::Rules,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Waits {
    engine: u32,
    files_of: u32,
    files: u32,
    meshes_of: u32,
    meshes: u32,
    textures_of: u32,
    textures: u32,
    #[serde(default)]
    loads_of: u32,
    #[serde(default)]
    loads: u32,
    #[serde(default)] // some releases have no such setting
    eager_of: u32,
    #[serde(default)]
    eager: u32,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Terrain {
    prepare: u32,
    prepare_prologue: u8,
    levels: u32,
    levels_prologue: u8,
    build: u32,
    eye: [u32; 3],
    grid: [u32; 2],
    count: u32,
    list: u32,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Moved {
    moved: u32,
    moved_prologue: u8,
    place: u32,
    node_of: u32,
    primitive_of: u32,
    world_of: u32,
    workspace_world: u32,
    number_of: u32,
    count: u32,
    character: u32,
}

/// Virtual methods of `RBX::Graphics::RenderView` this module names, in the order of `Rules::view`,
/// which has the number of each and, last, how many there are.
const ANOTHER: usize = 0;
const ADD_WINDOW: usize = 1;
const REMOVE_WINDOW: usize = 2;
const BIND: usize = 3;
const PREPARE: usize = 4;
const PERFORM: usize = 5;
const SET_VIEWPORT: usize = 6;
const SHOWN: usize = 7;
/// Show a screen of the size given, that of a simulated device, and no longer.
const DEVICE: usize = 8;
const NO_DEVICE: usize = 9;
const CLEAR: usize = 10;
const SETTLED: usize = 11;
const WORKSPACE: usize = 12;
const STATS: usize = 13;
const DATA_MODEL: usize = 14;
const TAKE_LOST: usize = 15;
const DESTROY: usize = 16;
/// Whether the headset is a simulated one, told to the view and asked of it.
const EMULATED: usize = 17;
const IS_EMULATED: usize = 18;
/// Asks the headset where it is.
const HEADSET: usize = 19;
const METHODS: usize = 20;
/// Prep takes no view with more.
const ROOM: usize = 96;

/// Where the view has the method.
fn number(method: usize) -> usize {
    RULES.get().unwrap().view[method] as usize
}

/// Of the renderer's context: its view, and the `RenderThrottleModel` with push and pop at
/// virtuals 2 and 3, whose kind 0 suppresses rendering.
const THROTTLE: usize = 0x28;

const SIZES: &str = "a picture has 1 to 16384 pixels on a side, and more than one in all";

/// What a graphics card can hold (D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION). At a single pixel the
/// engine's own drawing never ends.
fn drawable(&(width, height): &(u32, u32)) -> bool {
    let side = 1..=16384;
    side.contains(&width) && side.contains(&height) && width * height > 1
}

/// The size the viewport has while nothing is drawn; `None` when the mode is off.
pub fn size() -> Option<(u32, u32)> {
    static SIZE: OnceLock<Option<(u32, u32)>> = OnceLock::new();
    *SIZE.get_or_init(|| {
        let text = trace::env("RENIUM_HEADLESS")?;
        let size = text
            .split_once('x')
            .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
            .filter(drawable);
        if size.is_none() {
            trace::fault(crate::fault::SWITCH, SIZES);
        }
        size
    })
}

pub fn on() -> bool {
    size().is_some()
}

/// Only renium-headless and its test processes. The window can use a stand-in view too.
pub fn no_shell() -> bool {
    static NO_SHELL: OnceLock<bool> = OnceLock::new();
    *NO_SHELL.get_or_init(|| trace::env("RENIUM_NO_SHELL").is_some())
}

/// Whether the open file has changes that an earlier session of its place did not save.
pub(crate) fn restored() -> bool {
    let real = |path: &std::path::Path| std::fs::canonicalize(path).ok();
    let folder = || {
        let logs = std::path::PathBuf::from(std::env::var_os("RENIUM_HEADLESS_LOGS")?);
        real(&logs.with_file_name(renium_ipc::RESTORED))
    };
    folder().is_some_and(|folder| {
        let file = crate::luau::document_path().and_then(|file| real(file.as_ref()));
        file.is_some_and(|file| file.starts_with(folder))
    })
}

/// The server or a client of a test.
pub(crate) fn tested() -> bool {
    crate::LAUNCH.get().is_some_and(|l| l.role.is_some())
}

/// On a saturated Windows machine a ready thread can wait seconds for its turn.
/// Help only the editor, and only while Studio starts a test.
pub(crate) fn starting() {
    static WATCHING: AtomicBool = AtomicBool::new(false);
    if !no_shell()
        || tested()
        || crate::window::wine().is_some()
        || !Speed::Startup.on()
        || WATCHING.swap(true, Relaxed)
    {
        return;
    }
    std::thread::spawn(|| {
        let clock = crate::frame::clock;
        let until = clock() + 26_000;
        let mut budget: Option<(u64, u64)> = None;
        loop {
            let last = clock();
            let pause = if budget.is_some() { 19 } else { 50 };
            std::thread::sleep(Duration::from_millis(pause));
            let now = clock();
            if now >= until || !crate::worker::starts() {
                break;
            }
            if budget.is_none() && now - last < 150 {
                continue;
            }

            // SAFETY: this process and thread only, with writable time records.
            unsafe {
                let process = GetCurrentProcess();
                let [mut born, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
                if GetProcessTimes(process, &mut born, &mut end, &mut kernel, &mut user) == 0 {
                    break;
                }
                let ticks = |t: FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
                let cpu = (ticks(kernel) + ticks(user)) / 10_000;
                // Count all threads. Once the editor gets a quarter of one processor
                // it needs no help. Carry at most 25 ms of unused time forward.
                let due = match budget {
                    Some((at, used)) => (at + (cpu - used) * 4).max(now.saturating_sub(100)),
                    None => {
                        // This thread must get to give the processors back on time.
                        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
                        now
                    }
                };
                budget = Some((due, cpu));
                if due <= now && GetPriorityClass(process) == NORMAL_PRIORITY_CLASS {
                    SetPriorityClass(process, ABOVE_NORMAL_PRIORITY_CLASS);
                    std::thread::sleep(Duration::from_millis(5));
                    if GetPriorityClass(process) == ABOVE_NORMAL_PRIORITY_CLASS {
                        SetPriorityClass(process, NORMAL_PRIORITY_CLASS);
                    }
                }
            }
        }
        WATCHING.store(false, Relaxed);
    });
}

fn keep_view() -> bool {
    static KEEP: OnceLock<bool> = OnceLock::new();
    *KEEP.get_or_init(|| trace::env("RENIUM_HEADLESS_KEEP_VIEW").is_some())
}

static BASE: AtomicUsize = AtomicUsize::new(0);
static RULES: OnceLock<Rules> = OnceLock::new();
static CREATE: AtomicUsize = AtomicUsize::new(0);
static RENDERER: AtomicUsize = AtomicUsize::new(0);
static MOVED: AtomicUsize = AtomicUsize::new(0);
static LIGHT_SLEEP: AtomicUsize = AtomicUsize::new(0);
static LOOK: AtomicUsize = AtomicUsize::new(0);
/// Whether the engine draws the frame it is stepping, and the window on view.
static DRAW: AtomicBool = AtomicBool::new(false);
static STILL: AtomicBool = AtomicBool::new(false);
static ON_VIEW: AtomicUsize = AtomicUsize::new(0);

/// The stand-in. The engine uses it only through its virtual methods; the rest is ours. Lives as
/// long as the process, as Studio's view does; but the one for the server's side of a test in one
/// process, which Studio makes from the `first` with `ANOTHER`, lives as long as its tab.
#[repr(C)]
#[derive(Default)]
struct View {
    vtable: *const usize,
    data_model: usize,
    /// What the engine draws into; its virtual 1 returns the native window.
    surface: usize,
    window: usize,
    /// The renderer context that holds this view, once a renderer was built on it.
    context: usize,
    /// The real view in its place.
    real: usize,
    /// The world on view and the number of the last primitive in it when it was last drawn.
    world: usize,
    last: usize,
    first: usize,
    /// What scripts read behind the render step of this frame.
    size: (u32, u32),
    /// The size of the simulated device's screen, or zero.
    device: [u32; 2],
    /// Of a simulated headset, see `EMULATED`.
    emulated: bool,
    /// What `ANOTHER` was asked with: the native window with its scale, and the render settings.
    place: [usize; 5],
    settings: usize,
    /// The DataModel as Studio shares it, for the real view.
    shared: [usize; 2],
    /// A video request that arrived with no renderer to answer its graphics query.
    pending_video: usize,
}

static VIEWS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// The stand-in of `view`, which may be the real one in its place. Not while `VIEWS` is locked.
fn stand_in_of(view: usize) -> Option<&'static mut View> {
    let views = VIEWS.lock().unwrap();
    // SAFETY: stand-ins, used on the main thread.
    let mut views = views.iter().map(|&v| unsafe { &mut *(v as *mut View) });
    views.find(|v| &raw const **v as usize == view || v.real == view)
}

unsafe fn method(object: usize, index: usize) -> usize {
    unsafe { *(*(object as *const *const usize)).add(index) }
}

unsafe fn view_method(view: usize, method: usize) -> usize {
    unsafe { self::method(view, number(method)) }
}

unsafe extern "C" fn nothing<const N: usize>(_: usize, _: usize, _: usize, _: usize) -> usize {
    static SEEN: [AtomicBool; ROOM] = [const { AtomicBool::new(false) }; ROOM];
    if !SEEN[N].swap(true, Relaxed) {
        line(format_args!("headless: the engine called view method {N}"));
    }
    0
}

unsafe extern "C-unwind" fn bind(view: *mut View, shared: *mut [usize; 2]) {
    unsafe {
        let dm = (*shared)[0];
        forget_camera((*view).data_model);
        (*view).data_model = dm;
        IN_VIEW[0].store(dm, Relaxed);
        view_services(dm);
        // A plugin may run before the first frame. Studio's view has written its size by then. In a test
        // it comes with the first frame, after Roblox's chat has hidden itself on a small touch screen.
        if edits(dm) && can_write(dm) {
            let size = wanted_of(view as usize, (0, 0));
            if size.0 != 0 {
                let camera = write_viewport(dm, size);
                let mut first = FIRST_CAMERAS.lock().unwrap();
                first.insert(dm, InitialView { camera, size });
                OPENING.store(true, Release);
            }
        }
        crate::release_shared((*shared)[1]);
    }
}

/// The place in the editor, not the server or a client of a test.
unsafe fn edits(dm: usize) -> bool {
    const EDIT: u32 = 0;
    let kind = RULES.get().unwrap().lighting[2] as usize;
    dm != 0 && kind != 0 && unsafe { *((dm + kind) as *const u32) } == EDIT
}

/// # Safety
/// `dm` is a place.
pub(crate) unsafe fn can_write(dm: usize) -> bool {
    let check = RULES.get().unwrap().can_write as usize;
    type Check = extern "C-unwind" fn(usize) -> bool;
    check != 0 && unsafe { std::mem::transmute::<usize, Check>(BASE.load(Relaxed) + check)(dm) }
}

/// Do `work` with the right to change `dm`. The job that has it waits while the main thread draws, and
/// Studio's view borrows it for each part of `renderPrepare` that may run scripts.
///
/// # Safety
/// This thread has the right already, or the one that has it waits for this one.
pub(crate) unsafe fn borrowed(dm: usize, work: impl FnOnce()) {
    unsafe {
        if can_write(dm) {
            return work();
        }
        let [borrow, give_back] = RULES.get().unwrap().borrow;
        if borrow == 0 {
            return;
        }
        type Borrow = extern "C-unwind" fn(usize) -> usize;
        type GiveBack = extern "C-unwind" fn(usize, usize);
        let base = BASE.load(Relaxed);
        let lender = std::mem::transmute::<usize, Borrow>(base + borrow as usize)(dm);
        let give_back: GiveBack = std::mem::transmute(base + give_back as usize);
        let _end = crate::luau::Defer(|| give_back(dm, lender));
        work();
    }
}

// A place without a saved camera can get a new CurrentCamera between bind
// and the first plugin. Track the bound camera only up to the first frame.
#[derive(Clone, Copy)]
struct InitialView {
    camera: usize,
    size: (u32, u32),
}
static FIRST_CAMERAS: Mutex<BTreeMap<usize, InitialView>> = Mutex::new(BTreeMap::new());
static OPENING: AtomicBool = AtomicBool::new(false);

fn forget_camera(dm: usize) {
    if OPENING.load(Acquire) {
        let mut first = FIRST_CAMERAS.lock().unwrap();
        first.remove(&dm);
        OPENING.store(!first.is_empty(), Release);
    }
}

pub(crate) unsafe fn check_camera(dm: usize) {
    if !OPENING.load(Acquire) {
        return;
    }
    let Some(first) = FIRST_CAMERAS.lock().unwrap().get(&dm).copied() else {
        return;
    };
    unsafe {
        if can_write(dm) {
            let current = camera_of(dm);
            if current != 0 && current != first.camera {
                forget_camera(dm);
                write_viewport(dm, first.size);
            }
        }
    }
}

// GetService alone can't create the content providers, ControllerService or LodDataService.
unsafe fn view_services(dm: usize) {
    unsafe {
        if dm != 0 {
            type Service = extern "C-unwind" fn(usize) -> usize;
            let (base, r) = (BASE.load(Relaxed), RULES.get().unwrap());
            let container = dm + r.container_of as usize;
            let services = r.view_services.into_iter().chain([r.lod_data]);
            for get in services.filter(|&f| f != 0) {
                std::mem::transmute::<usize, Service>(base + get as usize)(container);
            }
        }
    }
}

static RUN_PLUGIN: AtomicUsize = AtomicUsize::new(0);

// Creating Lighting at view binding can trigger a migration on a place that
// omitted it. Waiting for the first frame can miss a plugin's first read.
unsafe extern "C-unwind" fn run_plugin(manager: usize, model: *const [usize; 2], plugin: usize) {
    type Run = extern "C-unwind" fn(usize, *const [usize; 2], usize);
    type Get = extern "C-unwind" fn(usize) -> usize;
    let (base, r) = (BASE.load(Relaxed), RULES.get().unwrap());
    let [_, _, _, lighting] = r.lighting;
    // SAFETY: Studio holds the DataModel's write lock and passes a shared pointer.
    unsafe {
        let dm = (*model)[0];
        if edits(dm) {
            std::mem::transmute::<usize, Get>(base + lighting as usize)(
                dm + r.container_of as usize,
            );
        }
        std::mem::transmute::<usize, Run>(RUN_PLUGIN.load(Relaxed))(manager, model, plugin);
    }
}

// An Edit picture can keep the renderer alive into Play. Studio then binds
// the new model directly to it, but won't finish installing its services
// until it draws. The second view belongs to the Solo server.
unsafe extern "C-unwind" fn drawing_bind(view: usize, shared: *mut [usize; 2]) {
    unsafe {
        if stand_in_of(view).is_some_and(|v| v.first == 0) {
            IN_VIEW[0].store((*shared)[0], Relaxed);
            view_services((*shared)[0]);
        }
        type Bind = extern "C-unwind" fn(usize, *mut [usize; 2]);
        let f = *(REAL.load(Relaxed) as *const usize).add(number(BIND));
        on_device(|| std::mem::transmute::<usize, Bind>(f)(view, shared));
    }
}

/// The stack on which Studio works with its graphics device, and where it came to a fault there.
static DRAWS: AtomicUsize = AtomicUsize::new(0);
static FAULT: AtomicUsize = AtomicUsize::new(0);

/// Whether `work`, in which Studio draws or takes up what it draws, came to its end. Where the device
/// goes meanwhile Studio throws, or reads from what it was not given. Then there will be another.
///
/// # Safety
/// As `task::completes` says.
unsafe fn on_device(work: impl FnMut()) -> bool {
    let before = DRAWS.swap(crate::task::stack(), Relaxed);
    let _end = crate::luau::Defer(|| DRAWS.store(before, Relaxed));
    // SAFETY: the caller's word.
    let Err(why) = (unsafe { crate::task::told_when(crate::frame::device_gone, work) }) else {
        return true;
    };
    match FAULT.swap(0, Relaxed) {
        0 => lost(&why),
        at => lost(&format!("Studio read at +{at:#x} what it was not given")),
    }
    false
}

/// Whether a thread came to its fault because the device is gone. It throws there instead of going on.
///
/// # Safety
/// As `task::throw_at` says.
pub unsafe fn draws_on_nothing(at: &mut CONTEXT) -> bool {
    let (rip, base) = (at.Rip as usize, BASE.load(Relaxed));
    let gone = DRAWS.load(Relaxed) == crate::task::stack()
        && crate::d3d::module_of(rip) == Some(base)
        && crate::frame::device_gone()
        // SAFETY: the caller's word.
        && unsafe { crate::task::throw_at(at) };
    if gone {
        FAULT.store(rip - base, Relaxed);
    }
    gone
}

unsafe extern "C" fn data_model(view: *const View) -> usize {
    unsafe { (*view).data_model }
}

unsafe extern "C" fn workspace(view: *const View) -> usize {
    let (base, r) = (BASE.load(Relaxed), RULES.get().unwrap());
    unsafe {
        let f: extern "C" fn(usize) -> usize = std::mem::transmute(base + r.workspace as usize);
        f((*view).data_model + r.workspace_of as usize)
    }
}

unsafe extern "C-unwind" fn shown(view: *const View, on: bool) {
    let f = BASE.load(Relaxed) + RULES.get().unwrap().shown as usize;
    unsafe {
        let dm = (*view).data_model;
        if dm != 0 {
            std::mem::transmute::<usize, extern "C-unwind" fn(usize, bool)>(f)(dm, on);
        }
    }
}

/// The DataModels that Studio's view has, and the one beside it for the server of a test in one process.
/// The first view has none at the very beginning.
static IN_VIEW: [AtomicUsize; 2] = [AtomicUsize::new(usize::MAX), AtomicUsize::new(0)];

/// If Studio would draw `dm`. It does so with the server beside a client only while that is shown.
pub(crate) fn on_screen(dm: usize) -> bool {
    let [first, beside] = IN_VIEW.each_ref().map(|dm| dm.load(Relaxed));
    first == dm || first == usize::MAX || beside == dm && crate::luau::server_focused()
}

/// What Studio does to the interfaces of a place only as it draws them, in a frame that nobody draws.
///
/// # Safety
/// `dm` is locked, by this thread or by the job that waits for it.
unsafe fn interfaces(dm: usize) {
    if !on_screen(dm) {
        return;
    }
    // SAFETY: the caller's word.
    unsafe {
        crate::hits::frame(dm);
        crate::selection::frame(dm);
        crate::slides::frame(dm);
        crate::boards::frame(dm);
        crate::surfaces::frame(dm);
    }
}

/// Where Studio's renderer takes up the parts that are new.
unsafe extern "C-unwind" fn prepare(view: *mut View) {
    let (base, m) = (BASE.load(Relaxed), &RULES.get().unwrap().moved);
    unsafe {
        if (*view).data_model != 0 {
            let (dm, size) = ((*view).data_model, (*view).size);
            borrowed(dm, || _ = write_viewport(dm, size));
            interfaces(dm);
            size_is_back((*view).window);
        }
        if (*view).data_model != 0 && m.moved != 0 {
            (*view).world = word(workspace(view), m.workspace_world);
            (*view).last = word(base, m.count);
        }
    }
}

unsafe fn word(at: usize, of: u32) -> usize {
    unsafe { *((at + of as usize) as *const usize) }
}

/// Studio's renderer reads the place of each part it shows when the part moves or is let go, but
/// for the parts of characters. The engine works a place out from the part joined to it, and the
/// last digit depends on when.
unsafe extern "C-unwind" fn moved(part: usize) {
    let m = &RULES.get().unwrap().moved;
    unsafe {
        let primitive = word(part, m.primitive_of);
        let node = primitive + m.node_of as usize;
        let (world, number) = (word(primitive, m.world_of), word(node, m.number_of));
        let shown = |&v: &usize| {
            let v = &*(v as *const View);
            v.world == world && number <= v.last
        };
        let character = *((part + m.character as usize) as *const u8) & 2 != 0;
        if world != 0 && !character && VIEWS.lock().unwrap().iter().any(shown) {
            let place = BASE.load(Relaxed) + m.place as usize;
            std::mem::transmute::<usize, extern "C-unwind" fn(usize)>(place)(node);
        }
        std::mem::transmute::<usize, extern "C-unwind" fn(usize)>(MOVED.load(Relaxed))(part);
    }
}

// A part can move and go back to sleep between pictures. Studio then removes its
// light or emitter from the moving list before a frame picks up its final transform.
unsafe extern "C-unwind" fn light_sleep(scene: usize, node: usize, kind: u32) {
    type Notify = extern "C-unwind" fn(usize, usize, u32);
    type Invalidate = extern "C-unwind" fn(usize);
    let rules = RULES.get().unwrap();
    let (_, _, light, invalidate) = rules.light_sleep;
    let base = BASE.load(Relaxed);
    // SAFETY: the scene holds the binding while removing it. Queue the same update
    // as a property change, which Studio coalesces until the next prepare.
    unsafe {
        let table = word(node, 0);
        for (binding, update) in [
            (light, invalidate),
            rules.particle_sleep,
            rules.legacy_particle_sleep,
        ] {
            if table == base + binding as usize {
                std::mem::transmute::<usize, Invalidate>(base + update as usize)(node);
            }
        }
        std::mem::transmute::<usize, Notify>(LIGHT_SLEEP.load(Relaxed))(scene, node, kind);
    }
}

/// The counters Studio's stats show; a renderer that draws nothing has them at zero.
unsafe extern "C" fn stats(_: usize) -> usize {
    static ZERO: [u64; 8192] = [0; 8192];
    ZERO.as_ptr() as usize
}

unsafe extern "C" fn yes(_: usize) -> usize {
    1
}

/// The DataModel a view shows.
unsafe fn shown_by(view: usize) -> usize {
    type Get = extern "C-unwind" fn(usize) -> usize;
    unsafe { std::mem::transmute::<usize, Get>(view_method(view, DATA_MODEL))(view) }
}

/// The size `view` is to have, or `or` where nobody asked for one.
fn wanted_of(view: usize, or: (u32, u32)) -> (u32, u32) {
    let wanted = stand_in_of(view).and_then(|v| match v.device {
        [0, _] => crate::frame::wanted_size(v.window),
        [w, h] => Some((w, h)),
    });
    wanted.unwrap_or(or)
}

/// Once a frame before the render step, with the DataModel `view` shows locked for writing.
unsafe fn note_frame(view: usize) {
    let r = RULES.get().unwrap();
    unsafe {
        let dm = shown_by(view);
        if dm != 0 {
            let f: extern "C" fn(usize) -> usize =
                std::mem::transmute(BASE.load(Relaxed) + r.workspace as usize);
            let workspace = f(dm + r.workspace_of as usize);
            crate::effects::note_trails(dm + crate::luau::instance(), workspace);
            note_video(view, dm, r);
        }
    }
}

unsafe fn note_video(view: usize, dm: usize, r: &Rules) {
    let [current, signal, future, source, fire] = r.video;
    if fire == 0 || r.view_services[5] == 0 {
        return;
    }
    let base = BASE.load(Relaxed);
    unsafe {
        let get: extern "C-unwind" fn(usize) -> usize =
            std::mem::transmute(base + r.view_services[5] as usize);
        let service = get(dm + r.container_of as usize);
        if service == 0 {
            return;
        }
        let Some(v) = stand_in_of(view) else { return };
        let request = word(service, current);
        let pending = std::mem::take(&mut v.pending_video);
        if request == 0 {
            return;
        }
        SHOT.store(true, Relaxed);
        if v.real == 0 {
            v.pending_video = request;
        } else if pending == request && *((service + future as usize + 32) as *const u8) != 0 {
            // Studio's signal borrows the source and the shared state of the
            // outstanding graphics query. The service owns both under this lock.
            let query = [
                word(request, source),
                word(service, future),
                word(service, future + 8),
            ];
            let ask: extern "C-unwind" fn(usize, &[usize; 3]) =
                std::mem::transmute(base + fire as usize);
            ask(service + signal as usize, &query);
        }
    }
}

/// Once a frame before the render step, with the view's size in millimetres and the DataModel locked
/// for writing.
unsafe extern "C-unwind" fn set_viewport(view: usize, width: u32, height: u32) {
    let size = wanted_of(view, (width, height));
    if let Some(v) = stand_in_of(view) {
        v.size = size;
    }
    unsafe {
        let dm = shown_by(view);
        if dm != 0 {
            forget_camera(dm);
            note_frame(view);
            // Studio lays the interface out again as it draws it, so that scripts read its new size
            // together with the camera's. Without that the render step has to do it.
            write_interface(dm, size);
        }
    }
}

/// The Workspace of `dm`, or 0: a closing place gives it up before its services.
pub(crate) unsafe fn workspace_of(dm: usize) -> usize {
    let (base, r) = (BASE.load(Relaxed), RULES.get().unwrap());
    type Find = extern "C-unwind" fn(usize) -> usize;
    unsafe {
        let find = std::mem::transmute::<usize, Find>(base + r.workspace as usize);
        find(dm + r.workspace_of as usize)
    }
}

pub(crate) unsafe fn camera_of(dm: usize) -> usize {
    type Find = extern "C-unwind" fn(usize) -> usize;
    unsafe {
        let workspace = workspace_of(dm);
        if workspace == 0 {
            return 0;
        }
        let holder = workspace + RULES.get().unwrap().camera_of as usize;
        std::mem::transmute::<usize, Find>(method(holder, 1))(holder)
    }
}

/// What `renderPrepare` leaves for scripts to read. The render step before it still goes by the last
/// frame, the first one of a test by 1, 1.
unsafe fn write_viewport(dm: usize, (width, height): (u32, u32)) -> usize {
    let (base, r) = (BASE.load(Relaxed), RULES.get().unwrap());
    let at = |rva: u32| base + rva as usize;
    unsafe {
        type Find = extern "C-unwind" fn(usize) -> usize;
        let container = dm + r.container_of as usize;
        let screen = std::mem::transmute::<usize, Find>(at(r.screen))(container);
        if screen != 0 {
            std::mem::transmute::<usize, extern "C-unwind" fn(usize, u32, u32)>(at(r.screen_size))(
                screen,
                crate::qt::millimetres(width),
                crate::qt::millimetres(height),
            );
        }
        let camera = camera_of(dm);
        std::mem::transmute::<usize, extern "C-unwind" fn(usize, u32)>(at(r.camera_viewport))(
            camera,
            width & 0xffff | height << 16,
        );
        let gui = write_interface(dm, (width, height));
        if gui != 0 {
            std::mem::transmute::<usize, extern "C-unwind" fn(usize, usize)>(at(r.insets))(
                camera + r.camera_base as usize,
                gui + r.insets_of as usize,
            );
        }
        std::mem::transmute::<usize, extern "C-unwind" fn(usize, f32)>(at(r.camera_near))(
            camera,
            f32::from_bits(r.near),
        );
        camera
    }
}

/// The size of the screen that the interfaces of `dm` are laid out on, and what has it.
unsafe fn write_interface(dm: usize, (width, height): (u32, u32)) -> usize {
    let (base, r) = (BASE.load(Relaxed), RULES.get().unwrap());
    unsafe {
        type Find = extern "C-unwind" fn(usize) -> usize;
        type Set = extern "C-unwind" fn(usize, *const [f32; 4]);
        let gui =
            std::mem::transmute::<usize, Find>(base + r.gui as usize)(dm + r.container_of as usize);
        if gui != 0 {
            let rect = [0.0, 0.0, width as f32, height as f32];
            std::mem::transmute::<usize, Set>(base + r.gui_rect as usize)(gui, &rect);
        }
        gui
    }
}

/// `DEVICE` and `NO_DEVICE` of the stand-ins and of the real views in their places.
unsafe extern "C-unwind" fn device<const N: usize>(view: usize, width: u32, height: u32) {
    let v = stand_in_of(view).unwrap();
    // At actual resolution Studio turns off scaling, but fixes the widget at the device's size.
    // Stopping simulation frees it. Read it before fit() gives the renderer its own size.
    if N == NO_DEVICE
        && let Some([w, h]) = crate::qt::fixed_size(v.window)
    {
        return unsafe { device::<DEVICE>(view, w, h) };
    }
    v.device = if N == DEVICE { [width, height] } else { [0; 2] };
    line(format_args!("headless: device {:?}", v.device));
    if v.real != 0 {
        unsafe { real_device::<N>(v.real, v.device) };
        // Studio frees the widget's size, and its layout would stretch the view for a frame of a film.
        if let Err(e) = fit(v.window) {
            line(format_args!("headless: {e}"));
        }
    }
}

/// The same of Studio's view with its windows on.
unsafe extern "C-unwind" fn shown_device<const N: usize>(view: usize, width: u32, height: u32) {
    unsafe { real_device::<N>(view, [width, height]) };
    crate::frame::device_changed(N == NO_DEVICE);
}

unsafe fn real_device<const N: usize>(real: usize, [width, height]: [u32; 2]) {
    unsafe {
        let f = *(REAL.load(Relaxed) as *const usize).add(number(N));
        std::mem::transmute::<usize, extern "C-unwind" fn(usize, u32, u32)>(f)(real, width, height);
    }
}

/// `EMULATED` of the stand-ins and of the real views in their places. A real view that was not told
/// turns VR off with its next frame, as nobody wears a headset on this computer.
unsafe extern "C-unwind" fn emulated(view: usize, on: bool) {
    let v = stand_in_of(view).unwrap();
    v.emulated = on;
    if v.real != 0 {
        unsafe { real_emulated(v.real, on) };
    }
}

/// Nobody wears a headset here. Without a simulated one, its parts are at the origin in every frame.
unsafe extern "C-unwind" fn headset(view: *const View) {
    let (base, r) = (BASE.load(Relaxed), RULES.get().unwrap());
    let [find, reset] = r.unworn.map(|f| base + f as usize);
    // SAFETY: the engine's own functions, as its view calls them in a frame.
    unsafe {
        if r.unworn[1] != 0 && !(*view).emulated && (*view).data_model != 0 {
            type Service = extern "C-unwind" fn(usize) -> usize;
            let find = std::mem::transmute::<usize, Service>(find);
            let service = find((*view).data_model + r.container_of as usize);
            if service != 0 {
                std::mem::transmute::<usize, Service>(reset)(service);
            }
        }
    }
}

unsafe extern "C-unwind" fn is_emulated(view: usize) -> bool {
    stand_in_of(view).unwrap().emulated
}

unsafe fn real_emulated(real: usize, on: bool) {
    unsafe {
        let f = *(REAL.load(Relaxed) as *const usize).add(number(EMULATED));
        std::mem::transmute::<usize, extern "C-unwind" fn(usize, bool)>(f)(real, on);
    }
}

/// The size of a picture that is to be `width` by `height`, or as it comes where these are zero. The
/// screen of a device keeps its shape and is not blown up.
pub fn picture_size(window: usize, width: u32, height: u32) -> Result<(u32, u32), String> {
    let given = |n: u32, or: u32| if n == 0 { or } else { n };
    let (w, h) = size().unwrap();
    let size = match view_of(window).map_or([0; 2], |v| v.device) {
        [0, _] => (given(width, w), given(height, h)),
        [w, h] => {
            let fit = |n: u32, of: u32| given(n, of) as f32 / of as f32;
            let fit = fit(width, w).min(fit(height, h)).min(1.);
            let side = |n: u32| (n as f32 * fit).round().max(1.) as u32;
            (side(w), side(h))
        }
    };
    if !drawable(&size) {
        return Err(SIZES.into());
    }
    // Omit intermediate passes at this size even before the first frame is presented.
    SIZE.store(u64::from(size.0) << 32 | u64::from(size.1), Relaxed);
    Ok(size)
}

macro_rules! methods {
    ($($n:literal)*) => { [$(nothing::<$n> as *const () as usize),*] };
}

fn stand_in() -> *const usize {
    static TABLE: OnceLock<[usize; ROOM]> = OnceLock::new();
    TABLE
        .get_or_init(|| {
            let mut t = methods!(0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24
                25 26 27 28 29 30 31 32 33 34 35 36 37 38 39 40 41 42 43 44 45 46 47 48 49 50 51
                52 53 54 55 56 57 58 59 60 61 62 63 64 65 66 67 68 69 70 71 72 73 74 75 76 77 78
                79 80 81 82 83 84 85 86 87 88 89 90 91 92 93 94 95);
            t[number(ANOTHER)] = another as *const () as usize;
            t[number(ADD_WINDOW)] = keep_window as *const () as usize;
            t[number(REMOVE_WINDOW)] = forget_window as *const () as usize;
            t[number(BIND)] = bind as *const () as usize;
            t[number(PREPARE)] = prepare as *const () as usize;
            t[number(PERFORM)] = undrawn as *const () as usize;
            t[number(HEADSET)] = headset as *const () as usize;
            t[number(SET_VIEWPORT)] = set_viewport as *const () as usize;
            t[number(SHOWN)] = shown as *const () as usize;
            t[number(DEVICE)] = device::<DEVICE> as *const () as usize;
            t[number(NO_DEVICE)] = device::<NO_DEVICE> as *const () as usize;
            t[number(EMULATED)] = emulated as *const () as usize;
            t[number(IS_EMULATED)] = is_emulated as *const () as usize;
            t[number(SETTLED)] = yes as *const () as usize;
            t[number(WORKSPACE)] = workspace as *const () as usize;
            t[number(STATS)] = stats as *const () as usize;
            t[number(DATA_MODEL)] = data_model as *const () as usize;
            t
        })
        .as_ptr()
}

/// What the engine asks of the view on the server's side goes to the real one while there is one:
/// no renderer is ever rebuilt on it.
#[unsafe(naked)]
unsafe extern "C-unwind" fn pass<const N: usize>() {
    std::arch::naked_asm!(
        "mov rax, [rcx + {real}]",
        "test rax, rax",
        "jz {nothing}",
        "mov rcx, rax",
        "mov rax, [rcx]",
        "jmp [rax + {method}]",
        real = const std::mem::offset_of!(View, real),
        nothing = sym nothing::<N>,
        method = const N * 8,
    )
}

macro_rules! passes {
    ($($n:literal)*) => { [$(pass::<$n> as *const () as usize),*] };
}

fn second_stand_in() -> *const usize {
    static TABLE: OnceLock<[usize; ROOM]> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = passes!(0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24
            25 26 27 28 29 30 31 32 33 34 35 36 37 38 39 40 41 42 43 44 45 46 47 48 49 50 51
            52 53 54 55 56 57 58 59 60 61 62 63 64 65 66 67 68 69 70 71 72 73 74 75 76 77 78
            79 80 81 82 83 84 85 86 87 88 89 90 91 92 93 94 95);
        // SAFETY: a table of `ROOM`.
        let first = unsafe { std::slice::from_raw_parts(stand_in(), ROOM) };
        for n in [
            SHOWN,
            DEVICE,
            NO_DEVICE,
            EMULATED,
            IS_EMULATED,
            SETTLED,
            WORKSPACE,
            STATS,
            DATA_MODEL,
        ] {
            t[number(n)] = first[number(n)];
        }
        t[number(BIND)] = second_bind as *const () as usize;
        t[number(PREPARE)] = second_prepare as *const () as usize;
        t[number(DESTROY)] = second_destroy as *const () as usize;
        t
    });
    table.as_ptr()
}

/// Studio shows the server's side of a test in one process: another view, beside the `view` that
/// stays with the client.
unsafe extern "C-unwind" fn another(
    view: usize,
    place: *const [usize; 5],
    settings: usize,
) -> usize {
    let place = unsafe { *place };
    new_stand_in(View {
        vtable: second_stand_in(),
        window: place[0],
        first: stand_in_of(view).unwrap() as *mut View as usize,
        place,
        settings,
        ..Default::default()
    })
}

unsafe extern "C-unwind" fn second_bind(view: *mut View, shared: *mut [usize; 2]) {
    unsafe {
        let view = &mut *view;
        let before = std::mem::replace(&mut view.shared, *shared);
        view.data_model = view.shared[0];
        IN_VIEW[1].store(view.data_model, Relaxed);
        if view.real != 0 {
            bind_real(view.real, view.shared);
        }
        crate::release_shared(before[1]);
    }
}

/// Studio's view shows the DataModel in `shared`, or none, and keeps a share of its own.
unsafe fn bind_real(real: usize, mut shared: [usize; 2]) {
    type Bind = extern "C-unwind" fn(usize, *mut [usize; 2]);
    unsafe {
        if shared[1] != 0 {
            (*((shared[1] + 8) as *const std::sync::atomic::AtomicU32)).fetch_add(1, Relaxed);
        }
        std::mem::transmute::<usize, Bind>(view_method(real, BIND))(real, &mut shared);
    }
}

/// Before the server's side of each frame, with its DataModel locked for writing. Studio sizes only
/// the first view apart from this.
unsafe extern "C-unwind" fn second_prepare(view: *mut View, a: usize, b: usize) {
    type Prepare = extern "C-unwind" fn(usize, usize, usize);
    unsafe {
        set_viewport(view as usize, 0, 0);
        match (*view).real {
            0 => prepare(view),
            real => std::mem::transmute::<usize, Prepare>(view_method(real, PREPARE))(real, a, b),
        }
    }
}

unsafe extern "C-unwind" fn second_destroy(view: *mut View, _: u32) -> usize {
    VIEWS.lock().unwrap().retain(|&v| v != view as usize);
    unsafe {
        let view = Box::from_raw(view);
        // The next test may have its own already.
        let _ = IN_VIEW[1].compare_exchange(view.data_model, 0, Relaxed, Relaxed);
        forget_camera(view.data_model);
        crate::frame::gone(view.window);
        if view.real != 0 {
            destroy(view.real, true);
        }
        crate::release_shared(view.shared[1]);
    }
    view as usize
}

unsafe fn destroy(real: usize, free: bool) {
    type Destroy = extern "C-unwind" fn(usize, u32);
    crate::effects::gone(real);
    unsafe { std::mem::transmute::<usize, Destroy>(view_method(real, DESTROY))(real, free.into()) };
}

/// Studio's own methods of the views that carry some of ours.
static REAL: AtomicUsize = AtomicUsize::new(0);

/// Put `ours`, each with what it stands for, in front of the methods of Studio's `view`.
unsafe fn front(view: usize, ours: &[(usize, usize)]) {
    static TABLE: OnceLock<[usize; ROOM + 1]> = OnceLock::new();
    unsafe {
        let table = *(view as *const usize);
        REAL.store(table, Relaxed);
        let ours = TABLE.get_or_init(|| {
            // The slot before the methods holds the type information.
            let mut t = [0; ROOM + 1];
            let all = 1 + number(METHODS);
            t[..all].copy_from_slice(std::slice::from_raw_parts(
                (table as *const usize).sub(1),
                all,
            ));
            let kept = [
                (ADD_WINDOW, add_window as *const () as usize),
                (REMOVE_WINDOW, remove_window as *const () as usize),
                (CLEAR, clear as *const () as usize),
            ];
            for &(which, method) in ours.iter().chain(&kept) {
                t[1 + number(which)] = method;
            }
            t
        });
        *(view as *mut usize) = ours.as_ptr().add(1) as usize;
    }
}

/// Whether everything on `view` is loaded and built (it logs "Waiting On: ..." if not).
unsafe fn settled(view: usize) -> bool {
    unsafe {
        std::mem::transmute::<usize, extern "C-unwind" fn(usize) -> bool>(view_method(
            view, SETTLED,
        ))(view)
    }
}

/// Whether the clouds before the sun were measured since the first picture was asked for.
static MEASURED: AtomicBool = AtomicBool::new(false);

/// Clouds move: the engine measures every fifth frame how much of the sun they leave, and lets its light
/// follow over seconds. A view would count as loaded in one frame of five, and at first after three
/// seconds. For a picture the light is what was measured last, and what is measured next does not count.
unsafe fn settled_now(view: usize, engine: usize, watched: bool) -> bool {
    let rules = RULES.get().unwrap();
    let [held, known, under_way, now, last] = rules.clouds.map(|n| n as usize);
    // SAFETY: the engine's own objects, between two frames.
    unsafe {
        let scene = *((engine + rules.rays[0] as usize) as *const usize);
        let clouds = *((scene + held) as *const usize);
        if clouds == 0 || *((clouds + known) as *const u8) == 0 {
            return settled_here(view, engine);
        }
        let under_way = (clouds + under_way) as *mut u32;
        let [now, last] = [now, last].map(|at| (clouds + at) as *mut f32);
        let (was, light) = (*under_way, *now);
        if was == 0 {
            MEASURED.store(true, Relaxed);
        }
        if MEASURED.load(Relaxed) && (!watched || (*last - light).abs() < 0.1) {
            (*under_way, *now) = (0, *last);
        }
        let settled = settled_here(view, engine);
        *under_way = was;
        // Somebody who watches, or a film, sees no jump.
        if watched {
            *now = light;
        }
        settled
    }
}

/// How many skies were begun since a picture was last asked for, and with what the last one was.
static SKIES: Mutex<(u32, [u32; 67])> = Mutex::new((0, [0; 67]));

/// With a `Sky` and an `Atmosphere` the engine works out the sky beside the frames, and begins anew when
/// the sun or the light has changed. While the day goes by it is never done, and no view would count as
/// loaded. This is what it still has to do for the `scene`, once that is only the next sky and the one
/// on view was begun after the picture was asked for.
unsafe fn next_sky(scene: usize) -> Option<*mut u32> {
    const WITH_AIR: u32 = 1;
    /// The light has changed, and a sky is under way. The rest are images still to come.
    const NEXT: u32 = 8 | 16;
    let [mode, sky] = match RULES.get()?.sky {
        [0, _] if crate::fixed::known() => [0x290, 0x730], // Older manifests.
        [0, _] | [_, 0] => return None,
        fields => fields.map(|n| n as usize),
    };
    // SAFETY: the engine's own objects, between two frames. What a sky is begun with only changes in one.
    unsafe {
        if *((scene + mode) as *const u32) != WITH_AIR {
            return None;
        }
        let sky = *((scene + sky) as *const usize);
        let begun = *((sky + 0x11c) as *const _);
        let mut skies = SKIES.lock().unwrap();
        if skies.1 != begun {
            *skies = (skies.0 + 1, begun);
        }
        let to_do = (sky + 8) as *mut u32;
        (skies.0 > 2 && *to_do & !NEXT == 0).then_some(to_do)
    }
}

/// Both managers keep their own pixels. Upload their dirty rectangles
/// directly instead of keeping a pair of staging textures for each image.
pub(crate) fn direct_uploads() {
    let Some(rules) = RULES.get() else { return };
    let address = |rva: u32| BASE.load(Relaxed) + rva as usize;
    let clear = |at: usize| {
        // SAFETY: the flag immediate in a checked call, before texture creation.
        unsafe {
            let flags = *(at as *const u8);
            if matches!(flags, 13 | 15) {
                crate::net::patch_code(at, &[flags & !8]);
            }
        }
    };
    if Speed::AtlasUpload.on() {
        if rules.atlas_upload.is_empty() && crate::fixed::known() {
            clear(crate::fixed::at(0x5545c9d));
            clear(crate::fixed::at(0x554650c));
        }
        for &site in &rules.atlas_upload {
            clear(address(site));
        }
    }
    if Speed::DynamicUpload.on()
        && let Some([flags, map]) = crate::fixed::sites(
            BASE.load(Relaxed),
            rules.dynamic_upload,
            [0x54711cb, 0x5475e6f],
        )
    {
        // SAFETY: select the manager's direct path with an empty mapping
        // (mov [rdx], r8 with r8 = 0) before taking out its staging textures.
        if unsafe { crate::net::patch_code(map, &[0x4c, 0x89, 0x02]) } {
            clear(flags);
        }
    }
}
/// How many frames in a row the engine took the time for all the light that was due before them.
static LIT: AtomicU32 = AtomicU32::new(0);

/// What moves or shines differently with every frame has the light around it due again right after each
/// one, and where a frame takes longer than a step of the game no view would count as loaded. This is
/// what has the `engine` ask for light that is due, once only what has changed since the last frame is.
unsafe fn next_light(engine: usize) -> Option<*mut u8> {
    if LIT.load(Relaxed) < 2 {
        return None;
    }
    let [wrapper, cpu] = crate::fixed::sites(
        BASE.load(Relaxed),
        RULES.get()?.light_grid,
        [0x54a5040, 0x566ad70],
    )?;
    // SAFETY: the engine's own object, between two frames, with the method that asks whether some is due.
    unsafe {
        let of = |at: usize| *(at as *const usize);
        let asks = |grid: usize| of(of(grid) + 14 * 8);
        let mut grid = of(engine + 0xcc0);
        if asks(grid) == wrapper {
            grid = of(grid + 0x10); // that one only stands in front of it
        }
        if asks(grid) != cpu {
            return None;
        }
        // Another thread has some, or it is on its way to the card.
        let parts = of(grid + 0x18128);
        let under_way = *((grid + 0x18168) as *const u8) != 0
            || of(grid + 0x18178) != of(grid + 0x18180)
            || of(parts + 0x53478) != of(parts + 0x53480)
            || of(parts + 0x53490) != of(parts + 0x53498);
        (!under_way).then_some((grid + 0xb9) as *mut u8)
    }
}

/// `settled`, wherever the camera has gone since the engine sent the rays for the reflections of the
/// room: it sends them again only when that is some way off, and until then a view would not count as
/// loaded for seconds.
unsafe fn settled_here(view: usize, engine: usize) -> bool {
    let rules = RULES.get().unwrap();
    let [scene, map, rays, camera, from @ ..] = rules.rays.map(|n| n as usize);
    // SAFETY: the engine's own objects, between two frames. While no ray is on its way nobody else
    // looks at the places.
    unsafe {
        let of = |at: usize, by: usize| *((at + by) as *const usize);
        let scene = of(engine, scene);
        let map = of(scene, map);
        let rays = of(map, rays);
        if (*(rays as *const AtomicU32)).load(Acquire) != 0 {
            return settled(view);
        }
        let here = *((scene + camera) as *const [f32; 3]);
        let from = from.map(|at| (rays + at) as *mut [f32; 3]);
        let were = from.map(|at| at.replace(here));
        // A moving part in a room can queue another reflection on every frame,
        // just after the renderer swapped in the completed one. Ask about this
        // frame without that refresh, leaving the next frame to render it.
        let refresh = rules.reflections.and_then(|[jobs, blend]| {
            let jobs = (map + jobs as usize) as *mut usize;
            let blend = (map + blend as usize) as *mut f32;
            // No blend or pending change, faces complete, refresh queued.
            let flags = *blend.cast::<[u8; 4]>().sub(1);
            (EAGER.load(Relaxed) != 0 && *jobs == 1 && *blend == 0.0 && flags == [0, 0, 1, 1])
                .then_some((jobs, blend))
        });
        let settled = if let Some((jobs, blend)) = refresh {
            (*jobs, *blend) = (0, 1.0);
            let ready = settled(view);
            (*jobs, *blend) = (1, 0.0);
            ready
        } else {
            settled(view)
        };
        for (at, was) in from.into_iter().zip(were) {
            *at = was;
        }
        settled
    }
}

/// The textures belong to the engine, not to a place. One that closes while Roblox still owes it a
/// texture takes the answer along, and the engine would count that as under way for good: no view
/// would ever be loaded again. Each one under way holds the queue, so what is counted while only its
/// owner does is lost. Return whether there are still downloads in flight.
unsafe fn forget_lost(engine: usize) -> bool {
    static LAST: Mutex<(usize, i32)> = Mutex::new((0, 0));
    let waits = &RULES.get().unwrap().waits;
    if waits.loads == 0 {
        return true;
    }
    // SAFETY: the engine's own objects, between two frames. The queue begins with what
    // `enable_shared_from_this` keeps: itself, and its counts behind a virtual table.
    unsafe {
        let of = |at: usize, by: u32| *((at + by as usize) as *const usize);
        let queue = of(of(engine, waits.textures_of), waits.loads_of);
        let [this, counts] = *(queue as *const [usize; 2]);
        let loads = &*((queue + waits.loads as usize) as *const AtomicI32);
        let lost = loads.load(Acquire);
        let held = this != queue || (*((counts + 8) as *const AtomicU32)).load(Acquire) != 1;
        let now = if held { 0 } else { lost };
        // A new one is counted a moment before it holds the queue, so only what stays is lost.
        let before = std::mem::replace(&mut *LAST.lock().unwrap(), (queue, now));
        if now != 0 && before == (queue, now) {
            loads.fetch_sub(lost, AcqRel);
            line(format_args!(
                "headless: {lost} textures of a closed place never come"
            ));
            return false;
        }
        lost != 0
    }
}

/// Frames in a row that missed nothing. What arrives in one can ask for more in the next, as a
/// block of terrain does that changed while its mesh was made.
static WHOLE: AtomicU64 = AtomicU64::new(0);

/// With its windows on, Studio's view leaves out the frames nobody sees, and tells the shell when
/// more is to come.
unsafe extern "C-unwind" fn perform(view: usize, a: usize, b: usize, c: usize) {
    unsafe {
        draws::<PERFORM>(view, a, b, c);
        if crate::frame::take_answered() && !LOST.load(Relaxed) {
            forget_lost(*((view + RULES.get().unwrap().waits.engine as usize) as *const usize));
            let frames = if settled(view) {
                WHOLE.load(Relaxed) + 1
            } else {
                0
            };
            WHOLE.store(frames, Relaxed);
            if frames < 3 {
                crate::luau::reply(0, renium_ipc::Message::Unsettled);
            }
        }
    }
}

/// With its windows on, a view that has drawn says what the captures wait for.
unsafe fn note_loaded(view: usize) {
    if filming() || !on() && EAGER.load(Relaxed) != 0 {
        wait_for(&mut CAPTURES.lock().unwrap(), &[view]);
    }
}

/// The byte with which the engine does at once what it spreads over a hundred frames, while it is set.
static EAGER: AtomicUsize = AtomicUsize::new(0);
/// For the reflections of a room the engine sends 32 rays, one with each frame, and a view is not
/// loaded before the last. While a picture waits they all go at once.
unsafe extern "C-unwind" fn look(room: usize, world: usize, eye: usize, around: usize) {
    /// A ray is on its way; the room is found.
    const WAITS: u32 = 1;
    const FOUND: u32 = 2;
    static ONE: Mutex<()> = Mutex::new(());
    // SAFETY: the engine's own function, arguments and counters.
    unsafe {
        let at = |by: u32| &*((room + by as usize) as *const AtomicU32);
        let (state, step) = (at(0), at(RULES.get().unwrap().room_step));
        // Between two rays the engine may see none on its way and send another: not beside these.
        let Ok(_one) = ONE.try_lock() else {
            let _ = state.compare_exchange(WAITS, 0, AcqRel, Relaxed);
            return;
        };
        while state.load(Acquire) == WAITS {
            let look: unsafe extern "C-unwind" fn(usize, usize, usize, usize) =
                std::mem::transmute(LOOK.load(Relaxed));
            look(room, world, eye, around);
            let over = state.load(Acquire) == FOUND || step.load(Acquire) == 0;
            if over || EAGER.load(Relaxed) == 0 {
                break;
            }
            state.store(WAITS, Release);
        }
    }
}

/// Whether the engine's queue still has terrain, which a view does not count as something to come.
static TERRAIN: AtomicBool = AtomicBool::new(false);
/// Enable bulk work just for the terrain grid while a still waits for other files.
static TERRAIN_ONLY: AtomicUsize = AtomicUsize::new(0);
static PREPARE_TERRAIN: AtomicUsize = AtomicUsize::new(0);
static LEVELS: AtomicUsize = AtomicUsize::new(0);
/// With `EAGER` the engine would build terrain that changed as it draws: outside the place's lock, from
/// cells that a script is changing or has just freed. As it prepares it has the lock, and builds a newer
/// kind of terrain there by itself.
unsafe extern "C-unwind" fn prepare_terrain(terrain: usize) {
    let t = &RULES.get().unwrap().terrain;
    // SAFETY: the engine's own functions and objects, with the arguments it gives them as it draws.
    unsafe {
        let of = |at: usize, by: u32| *((at + by as usize) as *const usize);
        type Do = extern "C-unwind" fn(usize);
        std::mem::transmute::<usize, Do>(PREPARE_TERRAIN.load(Relaxed))(terrain);
        if crate::spare::ground_waits(terrain) {
            TERRAIN.store(true, Relaxed);
        }
        let grid = of(terrain, t.grid[0]);
        let only = TERRAIN_ONLY.swap(0, Relaxed) as *mut u8;
        if grid == 0 || only.is_null() && EAGER.load(Relaxed) == 0 {
            return;
        }
        if *((grid + t.grid[1] as usize) as *const u8) == 0 {
            // The grid has its own queue. Finish it under the place lock without
            // making the rest of the scene wait for downloads on this thread.
            struct Restore(*mut u8, u8);
            impl Drop for Restore {
                fn drop(&mut self) {
                    // SAFETY: the render setting lives as long as the engine.
                    unsafe { *self.0 = self.1 };
                }
            }
            let _restore;
            if !only.is_null() {
                let [from, to] = *((terrain + t.list as usize) as *const [usize; 2]);
                if from == to {
                    return;
                }
                _restore = Restore(only, only.replace(1));
            }
            let eye = of(of(terrain, t.eye[0]), t.eye[1]) + t.eye[2] as usize;
            type Levels = extern "C-unwind" fn(usize, usize);
            std::mem::transmute::<usize, Levels>(LEVELS.load(Relaxed))(terrain, eye);
            std::mem::transmute::<usize, Do>(BASE.load(Relaxed) + t.build as usize)(terrain);
        }
        if (*((terrain + t.count as usize) as *const AtomicU32)).load(Acquire) != 0 {
            TERRAIN.store(true, Relaxed);
        }
    }
}

/// `EAGER` leaves nothing to do here: what changed since is for the next frame.
unsafe extern "C-unwind" fn levels(terrain: usize, eye: usize) {
    let eager = EAGER.load(Relaxed) as *mut u8;
    // SAFETY: as above, on the thread that draws, which alone changes the setting and the list.
    unsafe {
        if eager.is_null() {
            type Levels = extern "C-unwind" fn(usize, usize);
            return std::mem::transmute::<usize, Levels>(LEVELS.load(Relaxed))(terrain, eye);
        }
        let list = RULES.get().unwrap().terrain.list as usize;
        let [from, to] = *((terrain + list) as *const [usize; 2]);
        if from != to {
            // It was prepared before `EAGER`. The queue takes this, until `wait_for` sets the byte again.
            *eager = 0;
            TERRAIN.store(true, Relaxed);
        }
    }
}

/// The viewport size, including a first frame that has yet to be presented.
static SIZE: AtomicU64 = AtomicU64::new(0);

/// Whether the next frame of a picture that waits for `left` files can wait too. The count goes on
/// without one, a frame only takes in what is there and asks for more. Drawn all the time, they keep
/// four processors busy for as long as a slow connection needs. Sixteen new files are worth a frame at
/// once, fewer up to a tenth of a second later.
fn not_yet(left: u64) -> bool {
    // The last count, what has changed since the last frame, and when that was.
    static LAST: Mutex<(u64, u64, Option<Instant>)> = Mutex::new((0, 0, None));
    let (count, new, drawn) = &mut *LAST.lock().unwrap();
    *new += std::mem::replace(count, left).abs_diff(left);
    let rest = Duration::from_millis(100) * 16_u32.saturating_sub(*new as u32) / 16;
    if Speed::PictureRest.on() && drawn.is_some_and(|at| at.elapsed() < rest) {
        return true;
    }
    (*new, *drawn) = (0, Some(Instant::now()));
    false
}

#[test]
fn a_waiting_picture_draws_for_many_new_files_or_after_a_rest() {
    assert!(!not_yet(1000));
    assert!(not_yet(1000));
    assert!(!not_yet(984));
    assert!(not_yet(983));
    std::thread::sleep(Duration::from_millis(100));
    assert!(!not_yet(983));
}

/// How many frames in a row an image was still to get finer while nothing loaded.
static SHARPENS: AtomicU32 = AtomicU32::new(0);

/// Whether everything on `views`, Studio's own, is loaded, and what is to come. Asked between two
/// frames: once the game has moved a step on, something that moves has its light to be made again.
fn wait_for(captures: &mut [Capture], views: &[usize]) {
    let full_rate =
        |c: &Capture| c.numbered && !c.path.as_os_str().is_empty() && c.interval.is_zero();
    // SAFETY: these are the live renderers of the view that will supply the pictures.
    let model = if on() && captures.iter().any(full_rate) {
        views.first().map_or(0, |&v| unsafe { shown_by(v) })
    } else {
        0
    };
    FULL_RATE.store(model, Relaxed);
    let mut eager = 0;
    let mut terrain = 0;
    let mut unseen = 0;
    // A capture enters the queue before it asks the view to draw. Counting that
    // idle update as a frame can miss the sharper textures a new camera needs.
    if captures.is_empty() || on() && !DRAW.load(Relaxed) {
        MEASURED.store(false, Relaxed);
        STILL.store(false, Relaxed);
        if captures.is_empty() {
            SHARPENS.store(0, Relaxed);
        }
    } else {
        let rules = RULES.get().unwrap();
        let waits = &rules.waits;
        let all = !TERRAIN.swap(false, Relaxed) && !views.is_empty();
        // Files, meshes, and 1 for the textures.
        let mut each = [0_u64; 3];
        let (mut all, mut uploading, mut sharpens) = (all, false, false);
        // For a person Studio draws less where frames take long, and stays with that. So does a film;
        // one picture has the time for all of it, a game's screenshot too.
        let shot = FOR_SHOT.load(Relaxed);
        let film = |c: &Capture| c.numbered || c.path.as_os_str().is_empty() && !shot;
        let whole = on() && !captures.iter().any(film);
        STILL.store(whole, Relaxed);
        let watched = !on() || captures.iter().any(|c| c.saved != 0);
        let at_once = EAGER.load(Relaxed) as *const u8;
        // SAFETY: a byte of the engine's render settings, which the last frame was drawn with.
        let lit = !at_once.is_null() && unsafe { *at_once } != 0;
        LIT.store(if lit { LIT.load(Relaxed) + 1 } else { 0 }, Relaxed);
        for &view in views {
            // SAFETY: a view and what it draws with, on the thread that draws.
            unsafe {
                let of = |at: usize, by: u32| *((at + by as usize) as *const usize);
                let engine = of(view, waits.engine);
                // An older Studio does not ask them here.
                let settings = (waits.eager_of != 0).then(|| of(engine, waits.eager_of));
                let files = of(engine, waits.files_of);
                if files == 0 {
                    // A new view gets its place with its first frame.
                    all = false;
                    continue;
                }
                let downloading = forget_lost(engine);
                // Nobody waits longer for files that can't come for now because only their server is
                // away. Without them the view isn't whole.
                let (apart, more) = crate::net::hold::apart();
                let others = crate::sound::files::sounds(files) + apart;
                let coming = of(files, waits.files).saturating_sub(others);
                // Studio can count more files than it has asked for. They come with the others.
                let coming = if apart != 0 && !more { 0 } else { coming };
                each[0] += coming as u64;
                each[1] += of(of(engine, waits.meshes_of), waits.meshes) as u32 as u64;
                let ready = BASE.load(Relaxed) + waits.textures as usize;
                let ready: extern "C-unwind" fn(usize) -> bool = std::mem::transmute(ready);
                let textures = of(engine, waits.textures_of);
                if apart != 0 && coming == 0 && downloading {
                    all = false;
                } else if !ready(textures) || crate::spare::materials_load(textures) {
                    each[2] += 1;
                    // Studio counts a whole queue of texture uploads as one, even after
                    // the last file arrived. A large place can need many frames for it.
                    uploading |= !downloading;
                } else {
                    sharpens |= crate::spare::images_sharpen(textures);
                }
                if rules.terrain.build != 0 {
                    eager = settings.map_or(0, |at| at + waits.eager as usize);
                }
                // The engine gives the card twice as many pieces of terrain and one as it last had the
                // time for, and counts anew only when that takes too long: three with every frame.
                *((BASE.load(Relaxed) + rules.pieces as usize) as *mut f32) = 1e6;
                let sky = next_sky(of(engine, rules.rays[0]));
                let sky = sky.map(|at| (at, std::mem::take(&mut *at)));
                let light = next_light(engine).map(|at| (at, std::mem::take(&mut *at)));
                all &= settled_now(view, engine, watched);
                if let Some((at, to_do)) = sky {
                    *at = to_do;
                }
                if let Some((at, asks)) = light {
                    *at = asks;
                }
            }
        }
        // The next frames ask for the finer images that this one lacked. Nobody waits longer for one
        // that Studio has no room for.
        let turns = if sharpens && each == [0; 3] {
            SHARPENS.fetch_add(1, Relaxed) + 1
        } else {
            SHARPENS.store(0, Relaxed);
            0
        };
        if (1..=10).contains(&turns) {
            (all, each[2], uploading) = (false, 1, true);
        }
        let left = each.iter().sum();
        if captures[0].left != left || (captures[0].settled != 0) != all {
            line(format_args!(
                "headless: a picture waits for {left} files {each:?}, all built: {all}"
            ));
        }
        // The first frame asks for its files, and the last uploads need every frame.
        let waits = whole && left != 0 && !uploading;
        if waits && captures.iter().all(|c| c.saved == 0 && c.still != 0) && not_yet(left) {
            DRAW.store(false, Relaxed);
        }
        // The first frame discovers the files it needs. Starting EagerBulkExecution
        // before then can leave the scene dark. On the processor a still can
        // finish the scene in bulk once only the texture uploads remain.
        let early =
            whole && LEAVES_OUT.load(Relaxed) && captures[0].still != 0 && left == 1 && uploading;
        if whole && left > 1 && captures[0].still != 0 && Speed::TerrainFirst.on() {
            terrain = eager;
        }
        for c in captures.iter_mut() {
            if c.still == 0 && c.request != 0 && !views.is_empty() && !film(c) && no_shell() {
                crate::luau::reply(c.request, renium_ipc::Message::DrawingPicture);
            }
            c.settled = if all { c.settled + 1 } else { 0 };
            if on() && c.settled == 2 && c.saved == 0 {
                crate::luau::images::record();
            }
            if left != c.left {
                c.round.count(c.left, left);
                (c.left, c.since, c.still) = (left, Instant::now(), 0);
            }
            // An update can slip between queuing the capture and creating its view.
            // Only a real frame can tell the driver that Studio has started drawing.
            c.still += u32::from(!views.is_empty());
        }
        if left != 0 && !early || captures.iter().any(|c| c.saved != 0) {
            eager = 0;
        }
        // One of the engine's own targets could be a square.
        let size = SIZE.load(Relaxed);
        if LEAVES_OUT.load(Relaxed)
            && size >> 32 != size as u32 as u64
            && captures.iter().all(|c| !c.is_due())
        {
            unseen = size;
        }
    }
    TERRAIN_ONLY.store(if unseen != 0 { terrain } else { 0 }, Relaxed);
    UNSEEN.store(unseen, Relaxed);
    let was = EAGER.swap(eager, Relaxed);
    // SAFETY: a byte of the engine's render settings, which live as long as the engine.
    unsafe {
        if was != 0 && eager == 0 {
            *(was as *mut u8) = 0;
        }
        if eager != 0 {
            *(eager as *mut u8) = 1;
        }
    }
}

/// Studio's view on `surface`, which says when it misses something.
unsafe fn studio_view(surface: usize) -> usize {
    unsafe {
        let view = std::mem::transmute::<usize, extern "C-unwind" fn(usize) -> usize>(
            CREATE.load(Acquire),
        )(surface);
        front(
            view,
            &[
                (DEVICE, shown_device::<DEVICE> as *const () as usize),
                (NO_DEVICE, shown_device::<NO_DEVICE> as *const () as usize),
                (PREPARE, draws::<PREPARE> as *const () as usize),
                (PERFORM, perform as *const () as usize),
            ],
        );
        view
    }
}

/// The real view's methods while the bridge holds it: it draws only the frames that are wanted.
unsafe fn hold_back(view: usize) {
    unsafe {
        front(
            view,
            &[
                (ANOTHER, another as *const () as usize),
                (DEVICE, device::<DEVICE> as *const () as usize),
                (NO_DEVICE, device::<NO_DEVICE> as *const () as usize),
                (EMULATED, emulated as *const () as usize),
                (BIND, drawing_bind as *const () as usize),
                (SET_VIEWPORT, real_viewport as *const () as usize),
                (PREPARE, draws::<PREPARE> as *const () as usize),
                (PERFORM, draws::<PERFORM> as *const () as usize),
            ][if on() { 0 } else { 5 }..],
        );
    }
}

unsafe extern "C-unwind" fn real_viewport(view: usize, width: u32, height: u32) {
    if !on() {
        // A test process whose tab is not on view: a quarter of its frames keeps what it shows
        // loaded. The render step runs with every one.
        static FRAMES: AtomicU64 = AtomicU64::new(0);
        let quarter = FRAMES.fetch_add(1, Relaxed).is_multiple_of(4);
        DRAW.store(quarter || crate::frame::wanted(), Relaxed);
    }
    // SAFETY: the engine's own view, on the thread and at the time it calls this itself.
    unsafe {
        // A full-rate film hands over the last picture in drawn() on every frame.
        // Reading it back here as well can delay the camera by several milliseconds.
        if on() && FULL_RATE.load(Relaxed) == 0 {
            hand_over_finished();
        }
        match on() {
            true if draws_now(view) => {
                note_frame(view);
                measured(view);
            }
            // A test process keeps the size of its last drawn frame.
            true => set_viewport(view, width, height),
            false => real_size(view, width, height),
        }
    }
}

/// Studio measures its own widget, which has no say without a window. A real view hears the size that
/// the stand-in tells scripts, or `GuiService.ViewportDisplaySize` would change with every picture.
unsafe fn measured(real: usize) {
    let (width, height) = wanted_of(real, (0, 0));
    let mm = crate::qt::millimetres;
    unsafe { real_size(real, mm(width), mm(height)) };
}

unsafe fn real_size(real: usize, width: u32, height: u32) {
    unsafe {
        let f = *(REAL.load(Relaxed) as *const usize).add(number(SET_VIEWPORT));
        std::mem::transmute::<usize, extern "C-unwind" fn(usize, u32, u32)>(f)(real, width, height);
    }
}

/// The profiler counts frames where Studio's view has drawn one.
extern "C-unwind" fn undrawn() {
    let done = RULES.get().unwrap().frame_done as usize;
    if done != 0 {
        // SAFETY: the engine's own function, on the thread and at the time it calls it itself.
        unsafe {
            std::mem::transmute::<usize, extern "C-unwind" fn()>(BASE.load(Relaxed) + done)()
        };
    }
}

/// The other side of a test keeps its frames, which its scripts run with, but not their picture unless a
/// script waits for one. Before a place is there nobody sees one: Studio draws on while it opens, on the
/// thread the place needs.
fn draws_now(view: usize) -> bool {
    if !crate::luau::place_open() && Speed::EmptyView.on() && !crate::frame::wanted() {
        return false;
    }
    // Without its device the renderer is half made. `renew` replaces it, but Studio's next frame can
    // come first.
    if LOST.load(Relaxed) {
        return false;
    }
    let on_view = |v: &mut View| v.window == ON_VIEW.load(Relaxed) || BOTH.load(Relaxed);
    DRAW.load(Relaxed) && stand_in_of(view).is_none_or(on_view)
}

pub(crate) fn drawing() -> bool {
    DRAW.load(Relaxed)
}

/// Both sides of Solo share Studio's EditableMesh update queue. Preparing either
/// view can notify parts in the other, whose DataModel also needs its write lock.
fn other_model(view: usize) -> Option<usize> {
    let views = VIEWS.lock().unwrap();
    // SAFETY: the main thread prepares the two views in turn. The server view
    // borrows the client's renderer, so its client stays alive while it does.
    for &server in views.iter() {
        let server = unsafe { &*(server as *const View) };
        if server.first == 0 || server.real == 0 {
            continue;
        }
        let client = unsafe { (*(server.first as *const View)).real };
        let other = if view == client {
            server.real
        } else if view == server.real {
            client
        } else {
            continue;
        };
        let dm = unsafe { shown_by(other) };
        return (dm != 0 && dm != unsafe { shown_by(view) }).then_some(dm);
    }
    None
}

// A plugin can set QualityLevel just for the frame, between RenderStepped and
// PreAnimation. Between frames it already reads Automatic again.
unsafe fn picture_quality(view: usize) {
    let rules = RULES.get().unwrap();
    let waits = &rules.waits;
    // SAFETY: Studio's view and render settings on the thread preparing the frame.
    unsafe {
        let still = STILL.load(Relaxed);
        let by_hand = still && waits.eager_of != 0 && {
            let settings = word(word(view, waits.engine), waits.eager_of);
            // Studio stores QualityLevel and EditQualityLevel side by side.
            let levels = (settings + rules.quality_set as usize) as *const i32;
            *levels.add(usize::from(!tested() && !crate::luau::on_test())) != 0
        };
        *((BASE.load(Relaxed) + rules.quality as usize) as *mut i32) =
            if still && !by_hand { 21 } else { 0 };
    }
}

unsafe extern "C-unwind" fn draws<const N: usize>(view: usize, a: usize, b: usize, c: usize) {
    if N == PREPARE && crate::frame::device_gone() {
        lost("between two frames");
    }
    if draws_now(view) {
        unsafe {
            if N == PERFORM {
                note_bare(view);
            } else if on() {
                picture_quality(view);
                crate::effects::before_frame(view);
            }
            type Draw = extern "C-unwind" fn(usize, usize, usize, usize);
            let f = *(REAL.load(Relaxed) as *const usize).add(number(N));
            let draw = || std::mem::transmute::<usize, Draw>(f)(view, a, b, c);
            let both = N == PREPARE && on();
            let drawn = on_device(|| {
                if both && let Some(dm) = other_model(view) {
                    let _ = crate::luau::locked(dm, draw);
                } else {
                    draw();
                }
                if N == PREPARE && crate::luau::server_focused() {
                    server_panels(view);
                }
            });
            if N == PREPARE {
                size_is_back(stand_in_of(view).map_or(0, |v| v.window));
                let dm = shown_by(view);
                if dm != 0 {
                    crate::boards::frame(dm);
                }
            }
            type Take = extern "C-unwind" fn(usize, bool) -> bool;
            if N == PERFORM {
                if on() {
                    crate::effects::after_frame(view);
                }
                if std::mem::transmute::<usize, Take>(view_method(view, TAKE_LOST))(view, false) {
                    lost("marked");
                } else if drawn {
                    note_loaded(view);
                }
            }
        }
    } else if N == PREPARE {
        // SAFETY: the job this frame is for has locked the place.
        unsafe {
            let dm = shown_by(view);
            if dm != 0 {
                let shown = stand_in_of(view).map(|v| (v.size, v.window));
                if let Some((size, _)) = shown {
                    borrowed(dm, || _ = write_viewport(dm, size));
                }
                interfaces(dm);
                size_is_back(shown.map_or(0, |(_, window)| window));
            }
        }
    } else if !DRAW.load(Relaxed) && stand_in_of(view).is_none_or(|v| v.first == 0) {
        undrawn();
    }
}

/// Studio prepares the panels of the client and the edited place. Solo's server gets
/// its own viewport but no such pass, so its open panels would stay blank.
unsafe fn server_panels(view: usize) {
    let draw = RULES.get().unwrap().panels;
    if draw == 0 {
        return;
    }
    let kept = KEPT.lock().unwrap();
    let Some(dm) = kept.server_panel_model() else {
        return;
    };
    let context = kept.context;
    drop(kept);
    // SAFETY: this method of DataModelRenderer uses just its view and the context's
    // panel manager. It takes the live widgets of the given DataModel from the latter.
    unsafe {
        let render = |context: usize| {
            type Draw = extern "C-unwind" fn(&[usize; 3], usize);
            let renderer = [view, 0, *((context + 0x20) as *const usize)];
            std::mem::transmute::<usize, Draw>(BASE.load(Relaxed) + draw as usize)(&renderer, dm);
        };
        if on() {
            // attach_panel put it on the server's view. second_prepare holds its lock.
            if let Some(v) = stand_in_of(view)
                && v.first != 0
                && v.data_model == dm
            {
                render((*(v.first as *const View)).context);
            }
        } else if context != 0 && crate::luau::play_mode() != renium_ipc::PlayMode::Run {
            // With a window all panels are on the first view. Run already draws its server.
            let _ = crate::luau::locked(dm, || render(context));
        }
    }
}

/// Studio's view on `surface`, with `draws` in front of its two drawing methods.
unsafe fn real_view(surface: usize) -> usize {
    let started = Instant::now();
    unsafe {
        let view = std::mem::transmute::<usize, extern "C-unwind" fn(usize) -> usize>(
            CREATE.load(Acquire),
        )(surface);
        hold_back(view);
        line(format_args!(
            "headless: renderer created in {:?}",
            started.elapsed()
        ));
        view
    }
}

unsafe extern "C-unwind" fn create_view(surface: usize) -> usize {
    // SAFETY: the engine's own object, asked as the replaced function asks it.
    let window = unsafe {
        std::mem::transmute::<usize, extern "C-unwind" fn(usize) -> usize>(method(surface, 1))(
            surface,
        )
    };
    if !on() {
        let create = if tested() { real_view } else { studio_view };
        let view = unsafe { create(surface) };
        let mut kept = KEPT.lock().unwrap();
        (kept.view, kept.surface) = (view, surface);
        return view;
    }
    skip_textures(true);
    let rules = RULES.get().unwrap();
    let unseen = rules.unseen.into_iter().zip([1, 5, 1, 5, 0, 10]);
    for (at, value) in unseen.filter(|u| u.0 != 0) {
        let at = (BASE.load(Relaxed) + at as usize) as *mut u32;
        // SAFETY: a switch of the mapped host image, per the manifest.
        unsafe { AtomicU32::from_ptr(at) }.store(value, Relaxed);
    }
    let view = new_stand_in(View {
        vtable: stand_in(),
        surface,
        window,
        ..Default::default()
    });
    if keep_view() {
        let real = unsafe { real_view(surface) };
        stand_in_of(view).unwrap().real = real;
        return real;
    }
    view
}

fn new_stand_in(view: View) -> usize {
    let window = view.window;
    let view = Box::into_raw(Box::new(view)) as usize;
    VIEWS.lock().unwrap().push(view);
    line(format_args!(
        "headless: stand-in view for window {window:#x}"
    ));
    crate::frame::place(window);
    view
}

unsafe extern "C-unwind" fn renderer(
    this: usize,
    context: usize,
    window: usize,
    data_model: usize,
    fallback: usize,
) -> usize {
    let view = unsafe { *(context as *const usize) };
    let mut kept = KEPT.lock().unwrap();
    if let Some(view) = stand_in_of(view) {
        view.context = context;
    } else if kept.view == view {
        kept.context = context;
    }
    drop(kept);
    type New = extern "C-unwind" fn(usize, usize, usize, usize, usize) -> usize;
    let original = unsafe { std::mem::transmute::<usize, New>(RENDERER.load(Acquire)) };
    original(this, context, window, data_model, fallback)
}

/// What was there; page protection is restored at once.
unsafe fn overwrite<T>(at: usize, value: T) -> T {
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    let (at, size, mut old) = (at as *mut T, size_of::<T>(), 0);
    unsafe {
        VirtualProtect(at.cast(), size, PAGE_READWRITE, &mut old);
        let was = at.replace(value);
        VirtualProtect(at.cast(), size, old, &mut old);
        was
    }
}

static DYNAMIC_CAST: AtomicUsize = AtomicUsize::new(0);
static ADORNABLE: OnceLock<[(usize, usize); 7]> = OnceLock::new();

pub(crate) fn install_instance_casts(base: usize, (sites, offsets): ([u32; 9], [u32; 7])) {
    let Some([adorn, modify, tables @ ..]) = crate::fixed::sites(
        base,
        sites,
        [
            0x5176460, 0x51e67a0, 0x9e9e220, 0x9e9fc90, 0x9e99c70, 0xa673298, 0x9ea38c0, 0x9ea4520,
            0xa5e2d60,
        ],
    ) else {
        return;
    };
    let offsets = if sites.contains(&0) {
        [328, 328, 328, 328, 200, 200, 368]
    } else {
        offsets
    };
    let _ = ADORNABLE.set(std::array::from_fn(|i| (tables[i], offsets[i] as usize)));
    for (site, hook) in [
        (adorn, instance_cast::<true> as *const ()),
        (modify, instance_cast::<false> as *const ()),
    ] {
        // SAFETY: both sites call __RTDynamicCast on an Instance pointer.
        unsafe { crate::frame::redirect_call(base, site, hook as usize, &DYNAMIC_CAST) };
    }
}

/// When attaching a descendant, Studio looks for IAdornable and IModelModifier.
/// For these exact primary vtables, RTTI gives one nonvirtual IAdornable base
/// and no IModelModifier. Subclasses and other objects take the original path.
unsafe extern "C-unwind" fn instance_cast<const ADORN: bool>(
    object: usize,
    delta: i32,
    from: usize,
    to: usize,
    reference: i32,
) -> usize {
    if object != 0 {
        // SAFETY: the source of the cast is a live Instance on a checked image.
        let table = unsafe { *(object as *const usize) };
        if let Some(&(_, offset)) = ADORNABLE.get().unwrap().iter().find(|(t, _)| *t == table) {
            return if ADORN { object + offset } else { 0 };
        }
    }
    type Cast = extern "C-unwind" fn(usize, i32, usize, usize, i32) -> usize;
    let cast: Cast = unsafe { std::mem::transmute(DYNAMIC_CAST.load(Acquire)) };
    cast(object, delta, from, to, reference)
}

static FIRST_PROPERTY: AtomicUsize = AtomicUsize::new(0);
static PROPERTY_WALK: OnceLock<[usize; 5]> = OnceLock::new();

pub fn install_reference_properties(base: usize, calls: [u32; 7]) {
    let Some([a, b, walk @ ..]) = crate::fixed::sites(
        base,
        calls,
        [
            0x6cab50f, 0x6cab670, 0x341d9a0, 0x341d9d0, 0xe02e518, 0xe008000, 0xefd6000,
        ],
    ) else {
        return;
    };
    let _ = PROPERTY_WALK.set(walk);
    // SAFETY: the two walks in the replicator both begin with the same iterator.
    let hook = reference_properties as *const () as usize;
    for at in [a, b] {
        unsafe { crate::frame::redirect_call(base, at, hook, &FIRST_PROPERTY) };
    }
}

/// When an instance joins, Studio looks for references to other instances. It walks
/// every property, including inherited ones, just to reject most by their type.
/// Keep the reference descriptors in the same order. Values still come from Studio
/// on each instance, including references that can only be resolved later.
unsafe extern "C-unwind" fn reference_properties(out: usize, class: usize) -> usize {
    static CLASSES: Mutex<BTreeMap<usize, Box<[usize]>>> = Mutex::new(BTreeMap::new());
    let start = FIRST_PROPERTY.load(Acquire);
    let &[get, next, flag, begin, end] = PROPERTY_WALK.get().unwrap();
    // SAFETY: class tables in Studio's .data section and their reflection
    // descriptors live for the process. EnableObjectReplication also visits other types.
    unsafe {
        let first: extern "C-unwind" fn(usize, usize) -> usize = std::mem::transmute(start);
        if !(begin..end).contains(&class) || *(flag as *const u8) != 0 {
            return first(out, class);
        }
        let mut classes = CLASSES.lock().unwrap();
        let list = classes.entry(class).or_insert_with(|| {
            type Step = extern "C-unwind" fn(&mut [usize; 3]) -> usize;
            let get: Step = std::mem::transmute(get);
            let next: Step = std::mem::transmute(next);
            let mut cursor = [0; 3];
            first(cursor.as_mut_ptr() as usize, class);
            let mut refs = vec![0; 9];
            while cursor[2] != 0 {
                let property = get(&mut cursor);
                let kind = *((property + 0x70) as *const usize);
                if *((kind + 0x37) as *const u8) != 0 {
                    refs.extend([property, 0]);
                }
                next(&mut cursor);
            }
            // The flat form of the same iterator reads a pointer and a count of
            // two-word entries. Keep the entries beside the header at a stable address.
            let mut refs = refs.into_boxed_slice();
            refs[3] = refs[9..].as_ptr() as usize;
            refs[4] = (refs.len() - 9) / 2;
            refs[8] = 1;
            refs
        });
        first(out, list.as_ptr() as usize)
    }
}

static LAYOUT_OWNER: AtomicUsize = AtomicUsize::new(0);
static LAYOUT_ANCESTOR: AtomicUsize = AtomicUsize::new(0);
static LAYOUT_METHODS: OnceLock<([usize; 5], [usize; 3])> = OnceLock::new();

pub fn install_layout_owner(base: usize, rules: &crate::frame::Rules) {
    let Some([a, b, parent, methods @ ..]) = crate::fixed::sites(
        base,
        rules.layout_owner,
        [
            0x652671e, 0x65269b3, 0x6524c9e, 0xf19a40, 0xf2f830, 0x830ce0, 0xa57010, 0x6524a70,
        ],
    ) else {
        return;
    };
    // SAFETY: both calls in GuiBase2d's layout update use the same setter.
    let hook = layout_owner as *const () as usize;
    for at in [a, b] {
        unsafe { crate::frame::redirect_call(base, at, hook, &LAYOUT_OWNER) };
    }
    if crate::speed::Speed::LayoutAncestors.on() {
        let fields = rules.layout_fields.unwrap_or([111, 0x1c0, 0x638]);
        let _ = LAYOUT_METHODS.set((methods, fields.map(|d| d as usize)));
        // SAFETY: the recursive update of the parent in GuiBase2d's layout lookup.
        let hook = layout_ancestor as *const () as usize;
        unsafe { crate::frame::redirect_call(base, parent, hook, &LAYOUT_ANCESTOR) };
    }
}

/// Each descendant visits its ancestors, assigning each layout node its owner twice.
/// The setter replaces a weak pointer and writes the raw owner and a flag.
unsafe fn same_owner(node: usize, object: usize) -> bool {
    // SAFETY: the caller holds the GUI object and its node. Compare both words of
    // the weak pointer and let Studio handle an absent or expired owner as usual.
    unsafe {
        let owner = *((object + 8) as *const [usize; 2]);
        owner[0] != 0
            && owner[1] != 0
            && *((node + 0x68) as *const [usize; 2]) == owner
            && *((node + 0x80) as *const usize) == object
            && *((node + 0x88) as *const u8) == 1
            && (*((owner[1] + 8) as *const AtomicU32)).load(Relaxed) != 0
    }
}

unsafe extern "C-unwind" fn layout_owner(node: usize, object: usize) {
    // SAFETY: Studio's two calls with the node and its GUI object.
    unsafe {
        if same_owner(node, object) {
            return;
        }
        let set: extern "C-unwind" fn(usize, usize) =
            std::mem::transmute(LAYOUT_OWNER.load(Acquire));
        set(node, object);
    }
}

/// A descendant moving under a plain GUI revisits the whole chain. If the default nodes
/// already have the right owners and parents, the recursion only takes and drops references.
/// Otherwise Studio updates one ancestor after the other and asks here for each. Those up to the
/// changed one have been looked at by then, so a deep tree isn't gone through again at each level.
unsafe extern "C-unwind" fn layout_ancestor(object: usize) {
    thread_local!(static SEEN: Cell<usize> = const { Cell::new(0) });
    // SAFETY: the lookup holds this GuiBase2d. The tree cannot move during its layout update.
    unsafe {
        let seen = match SEEN.get() {
            0 => match changed_layout(object) {
                Some(above) => above,
                None => return,
            },
            seen => seen - 1,
        };
        SEEN.set(seen);
        let update: extern "C-unwind" fn(usize) =
            std::mem::transmute(LAYOUT_ANCESTOR.load(Acquire));
        update(object);
        SEEN.set(0);
    }
}

/// How far above the object the first GUI is whose layout changed, 0 for its own.
unsafe fn changed_layout(mut object: usize) -> Option<usize> {
    let &([gui, base, default, empty, parent_lookup], [slot, node_at, local]) =
        LAYOUT_METHODS.get().unwrap();
    type Class = extern "C-unwind" fn() -> usize;
    // SAFETY: Studio tests the same class intervals before reading GuiObject's layout
    // or continuing to a GuiBase2d parent. Both classes are initialized by the caller.
    unsafe {
        let gui = std::mem::transmute::<usize, Class>(gui)();
        let base = std::mem::transmute::<usize, Class>(base)();
        let word = |p| *(p as *const usize);
        let is_a = |o, class| {
            let [first, count] = *((class + 0x1c0) as *const [u16; 2]);
            let id = *((word(o + 0x18) + 0x1c0) as *const u16);
            id >= first && id - first <= count
        };
        let mut above = 0;
        loop {
            let node = word(object + node_at);
            // LayoutDefault's type getter returns 1. Leave other layouts to Studio.
            if word(word(node) + 4 * 8) != default || !same_owner(node, object) {
                return Some(above);
            }
            let link = *((node + 0x58) as *const [usize; 2]);
            let lookup = word(word(object) + slot * 8);
            if !is_a(object, gui) {
                // A layer collector's lookup returns an empty parent.
                return (lookup != empty || link != [0, 0]).then_some(above);
            }
            if lookup != parent_lookup || word(object + local) != 0 {
                return Some(above);
            }
            let parent = word(object + 0x60);
            if parent == 0 {
                return (link != [0, 0]).then_some(above);
            }
            if !is_a(parent, base)
                || link[0] == 0
                || link[0] == node
                || link[1] == 0
                || link != *((parent + node_at) as *const [usize; 2])
            {
                return Some(above);
            }
            object = parent;
            above += 1;
        }
    }
}

static STYLE_PARTS: AtomicUsize = AtomicUsize::new(0);

pub fn install_style_parts(base: usize, site: u32) {
    let at = if site != 0 {
        base + site as usize
    } else if crate::fixed::known() {
        crate::fixed::at(0xd7fde4) // Older manifests.
    } else {
        return;
    };
    // SAFETY: the only call of this function, in the step to a selector's next part.
    let hook = style_parts as *const () as usize;
    unsafe { crate::frame::redirect_call(base, at, hook, &STYLE_PARTS) };
}

/// Studio takes every part of a selector behind a pseudo element for another one and reads its class.
/// `.a` has none, so a rule for it within one for `::UICorner` ends ordinary Studio. Nothing matches it.
unsafe extern "C-unwind" fn style_parts(styles: usize, reached: usize) {
    // SAFETY: the caller holds the selector, whose parts take 0xb8 bytes each, and the number of the next.
    unsafe {
        let [parts, count] = **(reached as *const *const [usize; 2]);
        let next = *((reached + 0x18) as *const u8) as usize;
        if (next..count as u32 as usize).any(|n| *((parts + n * 0xb8 + 0x88) as *const usize) == 0)
        {
            return;
        }
        let go_on: extern "C-unwind" fn(usize, usize) =
            std::mem::transmute(STYLE_PARTS.load(Acquire));
        go_on(styles, reached);
    }
}

static CUT_ROW: AtomicUsize = AtomicUsize::new(0);
/// What gives a text an empty row, and what tells how high one is.
static ROWS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

pub fn install_cut_rows(base: usize, [add, high, cut]: [u32; 3]) {
    if cut == 0 {
        return;
    }
    ROWS[0].store(base + add as usize, Release);
    ROWS[1].store(base + high as usize, Release);
    // SAFETY: the only call of this function, where the last row of a text makes room for its "…".
    let hook = cut_row as *const () as usize;
    unsafe { crate::frame::redirect_call(base, base + cut as usize, hook, &CUT_ROW) };
}

/// Studio takes glyphs off the row and lays out the rest again, from where its first run starts to where
/// its last one ends. With words in both directions that can be nothing. Then no row is left, and Studio
/// writes the "…" over the memory before the rows. Such a text gets the empty row that others start with.
unsafe extern "C-unwind" fn cut_row(
    fonts: usize,
    text: usize,
    height: *mut f32,
    width: usize,
    scale: *const f32,
    glyphs: usize,
    cache: usize,
) {
    type Cut = extern "C-unwind" fn(usize, usize, *mut f32, usize, *const f32, usize, usize);
    type Add = extern "C-unwind" fn(usize, u32, u32, u32, u32, u32, bool);
    // SAFETY: the engine's own call and what it does itself for a text without rows. They are at 0xd8 and
    // their number at 0xe0.
    unsafe {
        std::mem::transmute::<usize, Cut>(CUT_ROW.load(Acquire))(
            fonts, text, height, width, scale, glyphs, cache,
        );
        if *((text + 0xe0) as *const u32) == 0 {
            let is = |at: usize| *((text + at) as *const u8) != 0;
            let add: Add = std::mem::transmute(ROWS[0].load(Acquire));
            let high: extern "C-unwind" fn(usize, u32) -> f32 =
                std::mem::transmute(ROWS[1].load(Acquire));
            add(text + 0xd8, 0, 0, 0, 0, 0, is(0x32f) && is(0x330));
            *height = high(text, 0) * *scale;
        }
    }
}

// TextScaled tries several sizes of the same text. The font provider needs the
// grapheme, requested font and locale, but never the size. Its answer is four
// fields copied by value. A font that was missing can arrive by the next
// layout, so reuse a lookup only within one synchronous size search.
static FIT_LABEL: AtomicUsize = AtomicUsize::new(0);
static PROVIDER: AtomicUsize = AtomicUsize::new(0);

#[repr(C)]
struct Span<T>(*const T, usize);
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct FontRequest {
    family: u32,
    weight: u32,
    style: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Face {
    provider: u32,
    font: u32,
    style: u8,
    source: u32,
}

type FontKey = (usize, FontRequest, u32, [u8; 8], usize);
type RunKey = (usize, usize, *const u32, usize, FontRequest);
#[derive(Default)]
struct Faces {
    letters: [Option<(FontKey, Face)>; 32],
    run: Option<(RunKey, FontRun)>,
}
thread_local! {
    static FACES: std::cell::RefCell<Option<Faces>> = const { std::cell::RefCell::new(None) };
}

unsafe extern "C-unwind" fn fit_label(
    this: usize,
    out: usize,
    text: usize,
    lines: usize,
    size: usize,
    wrap: usize,
    options: usize,
) -> usize {
    struct Clear;
    impl Drop for Clear {
        fn drop(&mut self) {
            FACES.with_borrow_mut(|s| *s = None);
        }
    }
    FACES.with_borrow_mut(|s| *s = Some(Faces::default()));
    let _clear = Clear;
    // SAFETY: the TextScaled search identified by fit_font, with all arguments unchanged.
    unsafe {
        type Fit =
            unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize, usize, usize) -> usize;
        let fit: Fit = std::mem::transmute(FIT_LABEL.load(Relaxed));
        fit(this, out, text, lines, size, wrap, options)
    }
}

unsafe extern "C-unwind" fn provider(
    this: usize,
    out: *mut Face,
    chars: &Span<u32>,
    font: &FontRequest,
    locale: &Span<u8>,
) -> *mut Face {
    type Lookup = unsafe extern "C-unwind" fn(
        usize,
        *mut Face,
        &Span<u32>,
        &FontRequest,
        &Span<u8>,
    ) -> *mut Face;
    // SAFETY: Studio's lookup, which returns its caller's one Face output slot.
    let lookup: Lookup = unsafe { std::mem::transmute(PROVIDER.load(Relaxed)) };
    let original = || unsafe { lookup(this, out, chars, font, locale) };
    if chars.1 != 1 || locale.1 > 8 || font.family == u32::MAX {
        return original();
    }
    // SAFETY: exactly one UTF-32 code point in this span.
    let ch = unsafe { *chars.0 };
    let slot = ch as usize % 32;
    let Some(cached) = FACES.with_borrow(|s| s.as_ref().map(|v| v.letters[slot])) else {
        return original();
    };
    let mut language = [0; 8];
    // SAFETY: Studio passes spans of UTF-32 and bytes. An empty locale can have a null pointer.
    if locale.1 != 0 {
        unsafe { std::ptr::copy_nonoverlapping(locale.0, language.as_mut_ptr(), locale.1) };
    }
    let key = (this, *font, ch, language, locale.1);
    if let Some((saved, face)) = cached
        && saved == key
    {
        // SAFETY: the same output slot that the original fills.
        unsafe { out.write(face) };
        return out;
    }
    let result = original();
    FACES.with_borrow_mut(|s| {
        if let Some(v) = s {
            // SAFETY: the original has filled the slot. There are no owned fields.
            v.letters[slot] = Some((key, unsafe { *result }));
        }
    });
    result
}

// The same search also repeats the split into font runs. For one span,
// one resolved font and one grapheme per character the two outputs are
// a single record and the input offsets. No glyphs or sizes carry over.
#[repr(C)]
#[derive(Clone, Copy)]
struct FontRun(Face, [u32; 4]);

#[repr(C)]
struct Small<T> {
    data: *mut T,
    len: u32,
    cap: u32,
}

static SPLIT: AtomicUsize = AtomicUsize::new(0);
static DIRECTIONS: AtomicUsize = AtomicUsize::new(0);

#[repr(C)]
struct DirectionRun {
    span: [u32; 2],
    glyphs: [u32; 2],
    rtl: u8,
}

// A saved font run proves that the previous size had one direction span
// covering this label. Layout resets the vector's end before each size,
// but only the glyph range changes. The paragraph direction stays on the label.
unsafe extern "C-unwind" fn directions(
    this: usize,
    text: &Span<u32>,
    runs: &mut [*mut DirectionRun; 3],
    rtl: *mut u8,
    mode: u32,
) {
    type Analyze =
        unsafe extern "C-unwind" fn(usize, &Span<u32>, &mut [*mut DirectionRun; 3], *mut u8, u32);
    let saved = FACES.with_borrow(|s| s.as_ref()?.run.map(|(key, _)| key));
    // SAFETY: the same synchronous search keeps the text and its vector alive.
    unsafe {
        if let Some((_, _, chars, len, _)) = saved
            && chars == text.0
            && len == text.1
            && runs[0] != runs[2]
        {
            (*runs[0]).glyphs = [0; 2];
            runs[1] = runs[0].add(1);
        } else {
            let analyze: Analyze = std::mem::transmute(DIRECTIONS.load(Acquire));
            analyze(this, text, runs, rtl, mode);
        }
    }
}

pub fn install_runs(base: usize, calls: [u32; 2]) {
    let Some([direction, run]) = crate::fixed::sites(base, calls, [0xd27e48, 0xd27fb6]) else {
        return;
    };
    // SAFETY: layout calls each splitter once, with the label's own direction vector.
    unsafe {
        if Speed::FitDirections.on() {
            crate::frame::redirect_call(
                base,
                direction,
                directions as *const () as usize,
                &DIRECTIONS,
            );
        }
        crate::frame::redirect_call(base, run, split as *const () as usize, &SPLIT)
    };
}

unsafe extern "C-unwind" fn split(
    this: usize,
    spans: &Span<u32>,
    first: usize,
    end: usize,
    text: &Span<u32>,
    legacy: usize,
    font: &FontRequest,
    locale: &Span<u8>,
    offsets: &mut Small<u32>,
    map: &Span<u32>,
    runs: &mut Small<FontRun>,
    options: usize,
) {
    type Split = unsafe extern "C-unwind" fn(
        usize,
        &Span<u32>,
        usize,
        usize,
        &Span<u32>,
        usize,
        &FontRequest,
        &Span<u8>,
        &mut Small<u32>,
        &Span<u32>,
        &mut Small<FontRun>,
        usize,
    );
    // SAFETY: the layout caller passes the two empty vectors and the label's
    // immutable text, offsets and locale for each size in this synchronous fit.
    let original: Split = unsafe { std::mem::transmute(SPLIT.load(Acquire)) };
    let call = |offsets: &mut Small<u32>, runs: &mut Small<FontRun>| unsafe {
        original(
            this, spans, first, end, text, legacy, font, locale, offsets, map, runs, options,
        )
    };
    if first != 0
        || end != 1
        || spans.1 != 1
        || font.family == u32::MAX
        || text.1 == 0
        || text.1 != map.1
        || text.1 > offsets.cap as usize
        || offsets.len != 0
        || runs.len != 0
        || runs.cap == 0
        || unsafe { *spans.0 != 0 || *spans.0.add(1) as usize != text.1 }
    {
        return call(offsets, runs);
    }
    let key = (this, options, text.0, text.1, *font);
    let Some(saved) = FACES.with_borrow(|s| s.as_ref().map(|fit| fit.run)) else {
        return call(offsets, runs);
    };
    if let Some((old, run)) = saved
        && old == key
    {
        // SAFETY: the whole input fit above and Studio allocated both slots.
        unsafe {
            std::ptr::copy_nonoverlapping(map.0, offsets.data, map.1);
            runs.data.write(run);
        }
        offsets.len = map.1 as u32;
        runs.len = 1;
    } else {
        call(offsets, runs);
        if runs.len == 1 && offsets.len as usize == text.1 {
            FACES.with_borrow_mut(|s| {
                if let Some(fit) = s {
                    // SAFETY: Studio filled one record, with no owned fields.
                    fit.run = Some((key, unsafe { *runs.data }));
                }
            });
        }
    }
}

static DROP_TYPESETTER: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C-unwind" fn drop_typesetter(this: usize) {
    let base = BASE.load(Relaxed);
    let [_, _, field, destroy] = RULES.get().unwrap().typesetter;
    // SAFETY: the last shared owner is releasing this object. The original drops
    // the other members but omits the buffer that layout allocated on first use.
    unsafe {
        let buffer = ((this + field as usize) as *mut usize).replace(0);
        if buffer != 0 {
            let release =
                std::mem::transmute::<usize, extern "C" fn(usize)>(base + destroy as usize);
            release(buffer);
        }
        std::mem::transmute::<usize, extern "C-unwind" fn(usize)>(DROP_TYPESETTER.load(Relaxed))(
            this,
        );
    }
}

static DESCRIPTIONS: AtomicUsize = AtomicUsize::new(0);
static MARK: OnceLock<[usize; 3]> = OnceLock::new();

/// Studio's descriptions of the classes, 9 MB, for the API dump, `StudioService` and some services.
/// Its start reads them only to mark one member. Here their first use does both.
unsafe extern "C-unwind" fn descriptions(out: *mut [usize; 2]) -> usize {
    static FIRST: Once = Once::new();
    type Give = unsafe extern "C-unwind" fn(*mut [usize; 2]) -> usize;
    type Find = unsafe extern "C-unwind" fn(usize, usize) -> usize;
    type Set = unsafe extern "C-unwind" fn(usize, usize, *const bool);
    // SAFETY: the engine's own functions with the arguments its start gives them.
    unsafe {
        let give: Give = std::mem::transmute(DESCRIPTIONS.load(Relaxed));
        // Again if Studio threw the first time.
        FIRST.call_once_force(|_| {
            let [member, find, mark] = *MARK.get().unwrap();
            let member = *(member as *const usize);
            if member == 0 {
                return;
            }
            // The engine keeps them too, so this reference may stay.
            let mut all = [0; 2];
            give(&mut all);
            let member = std::mem::transmute::<usize, Find>(find)(all[0], member);
            if member != 0 {
                let field = RULES.get().unwrap().description_field.unwrap_or(0xb8);
                let mark = *((*(mark as *const usize) + field as usize) as *const usize);
                let set = *((*(mark as *const usize) + 0x20) as *const usize);
                std::mem::transmute::<usize, Set>(set)(mark, member, &true);
            }
        });
        give(out)
    }
}

static MOVES: AtomicUsize = AtomicUsize::new(0);
static LEAVES: AtomicUsize = AtomicUsize::new(0);

/// A counter of the renderer has only a pointer into the `FrameRateManager` it is in, which goes
/// with the renderer. A script may hold the counter for longer, as the game menu does, so it takes
/// its last number along.
unsafe fn keep_number(counter: usize) {
    let base = BASE.load(Relaxed);
    let [_, _, _, from, plain, kinds @ ..] = RULES.get().unwrap().counters;
    // SAFETY: a living Instance, and a counter's fields per the manifest. It has room for a
    // function with three words of its own, and one on a pointer uses two.
    unsafe {
        let class = *(counter as *const usize);
        let get = (counter + from as usize) as *mut [usize; 3];
        if kinds.iter().any(|&k| class == base + k as usize) && (*get)[0] == base + plain as usize {
            (*get)[2] = ((*get)[1] as *const usize).read_unaligned();
            (*get)[1] = &raw const (*get)[2] as usize;
        }
    }
}

/// `FrameRateManager` gets another `parent`, or none once its renderer is gone.
unsafe extern "C-unwind" fn moves(this: usize, parent: usize) {
    let [_, _, children, ..] = RULES.get().unwrap().counters;
    // SAFETY: the engine's own object, in the call that it makes under the DataModel's lock.
    unsafe {
        if parent == 0 {
            let list = *((this + children as usize) as *const *const [*const [usize; 2]; 2]);
            let [mut child, end] = list.as_ref().copied().unwrap_or([std::ptr::null(); 2]);
            while child != end {
                keep_number((*child)[0]);
                child = child.add(1);
            }
        }
        std::mem::transmute::<usize, extern "C-unwind" fn(usize, usize)>(MOVES.load(Relaxed))(
            this, parent,
        );
    }
}

/// A script moves or destroys a counter.
unsafe extern "C-unwind" fn leaves(this: usize, child: usize) {
    // SAFETY: as above.
    unsafe {
        keep_number(child);
        std::mem::transmute::<usize, extern "C-unwind" fn(usize, usize)>(LEAVES.load(Relaxed))(
            this, child,
        );
    }
}

static DESTROY_DEVICE: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C-unwind" fn destroy_device(this: usize, flags: u32) -> usize {
    type Destroy = unsafe extern "C-unwind" fn(usize, u32) -> usize;
    let [_, at] = RULES.get().unwrap().unreleased_adapters;
    // SAFETY: prep verified that this destructor leaves both COM references
    // alone. Copy them before the deleting destructor frees the object.
    unsafe {
        let [adapter, adapter3] = *((this + at as usize) as *const [Raw; 2]);
        let destroy: Destroy = std::mem::transmute(DESTROY_DEVICE.load(Relaxed));
        let result = destroy(this, flags);
        release(adapter3);
        release(adapter);
        result
    }
}

// Millions of geometry lookups in a large view. Studio multiplies in 32-bit pieces
// for each byte of the key, second half first. The product wraps at 128 bits.
extern "C-unwind" fn render_key(key: &[u8; 16]) -> u64 {
    let mut value = 0xcf47_0aac_6cb2_93d2_f52f_88bf_3230_7f8f_u128;
    for byte in u128::from_le_bytes(*key).rotate_left(64).to_le_bytes() {
        value = value.wrapping_mul((1 << 88) + 0x159) ^ u128::from(byte);
    }
    let folded = value as u64 ^ (value >> 64) as u64;
    u64::from((folded ^ (folded >> 32)) as u32)
}

#[test]
fn geometry_key_byte_order_and_carries() {
    assert_eq!(render_key(&std::array::from_fn(|i| i as u8)), 0xd3ac_cb9b);
    assert_eq!(render_key(&[0xff; 16]), 0x382d_f376);
}

static NEXT_MIP: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn install_mip_levels(base: usize, calls: [u32; 2]) {
    // Both the cost estimate and the request call the same level selector.
    let Some(sites) = crate::fixed::sites(base, calls, [0x56757d4, 0x54b613b]) else {
        return;
    };
    let select = next_mip as *const () as usize;
    for site in sites {
        // SAFETY: both calls and the packed texture fields were checked before startup.
        unsafe { crate::frame::redirect_call(base, site, select, &NEXT_MIP) };
    }
}

/// Each pack lists its sharpest mip in four bits, coarsest pack first. Once Studio
/// asks for the next level, the same file can supply all the way to that boundary.
fn mip_step(resident: u8, packs: u32) -> i32 {
    if resident != 15 {
        for i in 0..8 {
            let first = (packs >> (4 * i)) as u8 & 15;
            if first == 15 {
                break;
            }
            if first < resident {
                return i32::from(first) - i32::from(resident);
            }
        }
    }
    -1
}

#[test]
fn upgrades_stop_at_the_next_pack_boundary() {
    let packs = 0xffff_f036;
    assert_eq!(mip_step(15, packs), -1); // No texture yet.
    assert_eq!(mip_step(6, packs), -3);
    assert_eq!(mip_step(5, packs), -2);
    assert_eq!(mip_step(3, 0xf36), -1); // Padding follows the terminator.
}

unsafe extern "C-unwind" fn next_mip(texture: *const u8, mut step: i32) -> u8 {
    // SAFETY: the texture passed to the selector in the checked image. Only packed textures
    // (kind 3) have these boundaries. Studio still limits the step by the requested
    // resolution and its memory budget.
    unsafe {
        if step == -1 && UNSEEN.load(Relaxed) != 0 && *texture.add(0x180) == 3 {
            step = mip_step(*texture.add(0x184) & 15, *texture.add(0x78).cast::<u32>());
        }
        type Next = extern "C-unwind" fn(*const u8, i32) -> u8;
        std::mem::transmute::<usize, Next>(NEXT_MIP.load(Relaxed))(texture, step)
    }
}

static JOIN_TASKS: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn install_join_tasks(base: usize, call: u32) {
    if crate::launch::test_server()
        && Speed::JoinTasks.on()
        && crate::window::wine().is_some()
        && let Some([at]) = crate::fixed::sites(base, [call], [0x6e4774a])
    {
        let tasks = join_tasks as *const () as usize;
        // SAFETY: checked worker count call, before Studio starts.
        unsafe { crate::frame::redirect_call(base, at, tasks, &JOIN_TASKS) };
    }
}

/// Studio splits the first snapshot into one task per worker. On Wine the
/// writers can spend longer waiting for one another than writing the objects.
unsafe extern "C-unwind" fn join_tasks() -> usize {
    // SAFETY: Studio's own worker count at this call, before it divides the work.
    let workers: extern "C-unwind" fn() -> usize =
        unsafe { std::mem::transmute(JOIN_TASKS.load(Acquire)) };
    workers().min(8)
}

static CLUSTER_QUEUE: AtomicUsize = AtomicUsize::new(0);
static DECODE_CHUNK: AtomicUsize = AtomicUsize::new(0);

/// Loading the grid and preparing terrain for the first player.
pub(crate) fn install_terrain_join(base: usize, rules: &crate::frame::Rules) {
    use crate::{fixed::sites, frame::redirect_call};
    // SAFETY: checked allocation sequence and calls, before Studio starts.
    unsafe {
        if Speed::TerrainGrid.on()
            && let Some([at]) = sites(base, [rules.terrain_grid], [0x4a6f3ed])
        {
            // Studio enters and leaves the allocation tag on every row,
            // even after the first row has allocated the chunk's table.
            // Move the 12-byte empty-table check over the 17-byte tag change.
            let mut check = *(at as *const [u8; 29]);
            check.rotate_right(12);
            check[11] = 0x58; // jne epilogue, past the tag restore
            // Relocate the table address, tag load and call to set the tag.
            for (i, delta) in [(3, 17), (14, -12), (19, -12)] {
                let offset = &mut check[i..i + 4];
                let old = i32::from_le_bytes(offset.try_into().unwrap());
                offset.copy_from_slice(&(old + delta).to_le_bytes());
            }
            crate::net::patch_code(at, &check);
        }
        // Players wait for the whole terrain cache before the first chunk.
        if Speed::TerrainQueue.on()
            && let Some(calls) = sites(base, rules.terrain_queue, [0x6e10587, 0x6e10c44])
        {
            let create = cluster_queue as *const () as usize;
            for at in calls {
                redirect_call(base, at, create, &CLUSTER_QUEUE);
            }
        }
        if Speed::TerrainLength.on()
            && let Some([at]) = sites(base, [rules.terrain_length], [0x6df73d9])
        {
            let measure = chunk_length as *const () as usize;
            redirect_call(base, at, measure, &DECODE_CHUNK);
        }
    }
}

unsafe extern "C-unwind" fn cluster_queue(
    out: usize,
    name: usize,
    owner: usize,
    kind: u32,
    options: *mut u8,
) -> usize {
    type Create = unsafe extern "C-unwind" fn(usize, usize, usize, u32, *mut u8) -> usize;
    // SAFETY: both calls pass local queue options with a double in seconds
    // at +8. Let the one worker keep going for a frame, in the same order.
    unsafe {
        let budget = &mut *options.add(8).cast::<f64>();
        if *budget == 0.006 {
            *budget = 1.0 / 60.0;
        }
        let create: Create = std::mem::transmute(CLUSTER_QUEUE.load(Relaxed));
        create(out, name, owner, kind, options)
    }
}

/// At this call Studio discards the decoded box and keeps only the byte
/// count. It decodes the retained bytes again when applying the chunk.
unsafe extern "C-unwind" fn chunk_length(box_: *mut u32, data: *const u8, len: usize) -> usize {
    type Decode = unsafe extern "C-unwind" fn(*mut u32, *const u8, usize) -> usize;
    // SAFETY: the freshly constructed box starts with three dimensions.
    // Studio supplies the unread part of the packet and handles all errors.
    unsafe {
        if len != 0
            && box_.cast::<[u32; 3]>().read() == [16; 3]
            && let Some(n) = terrain_chunk_len(std::slice::from_raw_parts(data, len))
        {
            return n;
        }
        let decode: Decode = std::mem::transmute(DECODE_CHUNK.load(Relaxed));
        decode(box_, data, len)
    }
}

fn terrain_chunk_len(input: &[u8]) -> Option<usize> {
    let mut runs = input.iter();
    let mut left = 16usize.pow(3);
    while left > 0 {
        let header = runs.next()?;
        if header & 0x40 != 0 {
            runs.next()?; // occupancy
        }
        let mut count = 1;
        if header & 0x80 != 0 {
            count += usize::from(*runs.next()?);
            if count == 1 {
                runs.next()?; // water
            }
        }
        left = left.checked_sub(count)?;
    }
    Some(input.len() - runs.len())
}

#[test]
fn terrain_chunk_ends_after_exactly_4096_cells() {
    // 15 runs of 256, one of 254, one with occupancy and one with water.
    let mut packet = [0x82, 255].repeat(15);
    packet.extend([0x82, 253, 0x42, 77, 0x80, 0, 3]);
    assert_eq!(terrain_chunk_len(&packet[..packet.len() - 1]), None);
    let end = packet.len();
    packet.push(0x24);
    assert_eq!(terrain_chunk_len(&packet), Some(end));
    packet[end - 2] = 1; // the last run now spans two cells
    assert_eq!(terrain_chunk_len(&packet), None);
}

static TERRAIN_ROW: AtomicUsize = AtomicUsize::new(0);

/// Keep Studio's run encoder. Let its row lookup report a full row that
/// continues the current run, so the encoder needn't compare all 32 cells.
pub(crate) fn install_terrain_write(base: usize, call: u32) {
    use crate::net::patch_code;
    let Some([at]) = crate::fixed::sites(base, [call], [0x4a709e0]) else {
        return;
    };
    let count = [
        0xeb, 0x0b, // jump over this block in the alignment padding
        0x44, 0x01, 0xee, // add esi, r13d (run += width)
        0xe9, 0x2c, 1, 0, 0, // jump to the next row
    ];
    let row = [
        0x48, 0x85, 0xc0, 0x74, 0xdb, // test rax, rax / jz count
        0x4c, 0x8b, 0xc8, 0x4d, 0x8b, 0xd5, // original row pointer and width
    ];
    // SAFETY: the preparer checked the row loop. The call originally takes
    // x = 0 in edx. Pass the previous cell in ebx instead.
    unsafe {
        if patch_code(at - 29, &count) && patch_code(at + 5, &row) {
            crate::frame::redirect_call(base, at, write_row as *const () as usize, &TERRAIN_ROW);
            if TERRAIN_ROW.load(Acquire) != 0 && !patch_code(at - 2, &[0x8b, 0xd3]) {
                trace::fault(code::MANIFEST, "could not pass the previous terrain cell");
            }
        }
    }
}

unsafe extern "C" fn write_row(grid: usize, previous: u32, y: u32, z: u32) -> *const u8 {
    // SAFETY: Studio's lookup at x = 0 gives the first of width cells.
    // Water always ends a run, even if the following cell is identical.
    unsafe {
        let get: extern "C" fn(usize, u32, u32, u32) -> *const u8 =
            std::mem::transmute(TERRAIN_ROW.load(Acquire));
        let start = get(grid, 0, y, z);
        if previous & 0xff0000 == 0
            && *((grid + 0x10) as *const u32) == 32
            && uniform_row(start, previous as u16)
        {
            std::ptr::null()
        } else {
            start
        }
    }
}

/// A terrain row is uniform when every material matches, every non-air cell
/// is full and none holds water. The fourth byte per cell does not count.
unsafe extern "C" fn terrain_row(
    first: isize,
    water: *const u8,
    material: u8,
    end: isize,
) -> isize {
    let solid = if material == 0 {
        0
    } else {
        0xff00 | u16::from(material)
    };
    // SAFETY: the matched loop enters at byte 2 of end - first contiguous
    // four-byte cells. A full chunk has eight blocks of four cells each.
    let uniform = unsafe {
        let start = water.sub(2);
        if end - first == 32 {
            uniform_row(start, solid)
        } else {
            (0..(end - first) as usize).all(|i| {
                let p = start.add(i * 4);
                p.cast::<u16>().read_unaligned() == solid && p.add(2).read() == 0
            })
        }
    };
    if uniform { end } else { -1 }
}

/// Match material and occupancy and require zero water. Ignore padding.
unsafe fn uniform_row(start: *const u8, solid: u16) -> bool {
    use std::arch::x86_64::*;
    // SAFETY: callers supply eight blocks of four cells each.
    unsafe {
        let expected = _mm_set1_epi32(i32::from(solid));
        let mut matched = _mm_set1_epi32(-1);
        for i in 0..8 {
            let eq: __m128i;
            std::arch::asm!(
                "movdqu {eq}, [{p}]",
                "pcmpeqb {eq}, {expected}",
                p = in(reg) start.add(i * 16),
                expected = in(xmm_reg) expected,
                eq = out(xmm_reg) eq,
                options(pure, readonly, nostack, preserves_flags),
            );
            matched = _mm_and_si128(matched, eq);
        }
        _mm_movemask_epi8(matched) & 0x7777 == 0x7777
    }
}

#[test]
fn uniform_terrain_rows_ignore_only_padding() {
    let mut row = [[7u8, 255, 0, 19]; 32];
    let check = |cells: &[[u8; 4]; 32], len| {
        // SAFETY: all tested runs fit in the array, starting at its first cell.
        unsafe { terrain_row(0, cells.as_ptr().cast::<u8>().add(2), 7, len) }
    };
    assert_eq!(check(&row, 32), 32);
    for field in 0..3 {
        row[31][field] ^= 1;
        assert_eq!(check(&row, 32), -1);
        assert_eq!(check(&row, 31), 31);
        row[31][field] ^= 1;
    }
}

static TERRAIN_CELLS: AtomicUsize = AtomicUsize::new(0);

#[repr(C)]
struct CellGrid {
    width: u32,
    height: u32,
    depth: u32,
    pitch: u32,
    data: *const u8,
}

/// Copy the decoder's scratch cells into the grid Studio just allocated.
unsafe extern "C" fn copy_grid(grid: &CellGrid, cells: *const [u8; 4]) {
    let dest = grid.data.cast_mut().cast::<[u8; 4]>();
    let layer = (grid.width * grid.depth) as usize;
    let height = grid.height as usize;
    let pitch = grid.pitch as usize;
    // SAFETY: the decoder filled width * height * depth cells. The grid
    // stores consecutive rows with pitch cells between successive layers.
    unsafe {
        if pitch == layer {
            cells.copy_to_nonoverlapping(dest, layer * height);
        } else {
            for y in 0..height {
                cells
                    .add(y * layer)
                    .copy_to_nonoverlapping(dest.add(y * pitch), layer);
            }
        }
    }
}

// Find grass once per grid. Studio searches the same list for every voxel,
// tens of millions of times on a large place.
unsafe extern "C-unwind" fn terrain_cells(
    mut out: *mut u8,
    b: usize,
    c: usize,
    d: usize,
    e: usize,
    grid: *const CellGrid,
    options: usize,
    water: u8,
) -> u32 {
    // SAFETY: prep matches the grid, output and material record layouts.
    // Only the solid pass over the indexed grid takes this path. All other
    // formats and the second (water) pass use the original function.
    unsafe {
        let materials = if water == 0 && *((options + 0x28) as *const u32) == 0 {
            *((options + 0x10) as *const usize)
        } else {
            0
        };
        if materials == 0 {
            let native: extern "C-unwind" fn(
                *mut u8,
                usize,
                usize,
                usize,
                usize,
                *const CellGrid,
                usize,
                u8,
            ) -> u32 = std::mem::transmute(TERRAIN_CELLS.load(Relaxed));
            return native(out, b, c, d, e, grid, options, water);
        }
        let lookup = RULES.get().unwrap().terrain_cells[1];
        // The inlined lookup gives prep the index directly. A function
        // address cannot be in the first 23 bytes of the image header.
        let grass = if lookup < 23 {
            lookup
        } else {
            let index: extern "C-unwind" fn(u32) -> u8 =
                std::mem::transmute(BASE.load(Relaxed) + lookup as usize);
            u32::from(index(0x500))
        };
        let wet = *((options + 0x30) as *const u8) != 0;
        let g = &*grid;
        let mut flags = 0;
        for y in 0..g.height {
            let layer = g.data.add(4 * (y * g.pitch) as usize);
            for i in 0..g.width * g.depth {
                let v = layer.add(4 * i as usize);
                let m = *v;
                let solid = 2 * u8::from(m > 1);
                let liquid = m == 1 || wet && *v.add(2) != 0;
                let material = *((materials + 68 * usize::from(m) + 4) as *const u32);
                flags |= u8::from(liquid) | solid | (4 * u8::from(material == grass));
                // Only these three bytes belong to this pass.
                out.cast::<[u8; 3]>().write([solid, *v.add(1), 0]);
                out = out.add(8);
            }
        }
        u32::from(flags)
    }
}

pub fn install(base: usize, rules: &Rules) {
    if rules.create_view == 0 {
        if on() {
            trace::fault(
                code::MANIFEST,
                "this version of Studio is not one that headless can work with yet; the window can",
            );
        }
        return;
    }
    let detour = |rva: u32, n: u8, hook: usize, original| {
        // SAFETY: a function of the mapped host image and its prologue, per the manifest; the
        // engine has not run it yet.
        unsafe { crate::frame::detour(base + rva as usize, n.into(), hook, original) };
    };
    BASE.store(base, Relaxed);
    let _ = RULES.set(rules.clone());
    let [run, n, ..] = rules.lighting;
    if run != 0 && no_shell() && !tested() {
        detour(run, n as u8, run_plugin as *const () as usize, &RUN_PLUGIN);
    }
    // When a test with several players ends, Studio calls that out to every Studio of the session,
    // and each ends the test it runs itself. An engine calls it by a name its own processes share.
    // SAFETY: that name and a pointer to a function in `.rdata`, per the manifest.
    unsafe {
        overwrite(base + rules.end_test as usize, crate::launch::end_test());
        let own = overwrite(
            base + rules.take_out as usize,
            take_out as *const () as usize,
        );
        TAKE_OUT.store(own, Relaxed);
        if rules.bind_refused != 0 {
            let hook = bind_refused as *const () as usize;
            let own = overwrite(base + rules.bind_refused as usize, hook);
            BIND_REFUSED.store(own, Relaxed);
        }
        let [device, _] = rules.unreleased_adapters;
        if device != 0 && no_shell() && Speed::Trim.on() {
            let own = overwrite(base + device as usize, destroy_device as *const () as usize);
            DESTROY_DEVICE.store(own, Relaxed);
        }
    }
    #[cfg(feature = "wreck")]
    if crate::fixed::known() {
        crate::wreck::install(base);
    }
    crate::spare::install(base);
    crate::sound::files::install(base);
    if no_shell()
        && Speed::AllocationTime.on()
        && let Some(sites) =
            crate::fixed::sites(base, rules.allocation_time, [0x42e6143, 0x42e61e4])
    {
        // Both paths into each counter pass zero seconds. Replace the last
        // two multiplies and llround with their constant result. All counters still run.
        for site in sites {
            // SAFETY: two verified 14-byte conversions, before startup.
            unsafe { crate::net::patch_code(site, &[0x31, 0xc0, 0xeb, 10]) };
        }
    }
    let [on_move, on_leave, ..] = rules.counters;
    if on_move != 0 {
        // SAFETY: two entries of that class's own table in `.rdata`, per the manifest.
        unsafe {
            let own = overwrite(base + on_move as usize, moves as *const () as usize);
            MOVES.store(own, Relaxed);
            let own = overwrite(base + on_leave as usize, leaves as *const () as usize);
            LEAVES.store(own, Relaxed);
        }
    }
    detour(
        rules.create_view,
        rules.create_view_prologue,
        create_view as *const () as usize,
        &CREATE,
    );
    detour(
        rules.make,
        rules.make_prologue,
        make as *const () as usize,
        &MAKE,
    );
    detour(
        rules.renderer,
        rules.renderer_prologue,
        renderer as *const () as usize,
        &RENDERER,
    );
    detour(
        rules.device_error,
        rules.device_error_prologue,
        device_error as *const () as usize,
        &STUDIO_ENDS,
    );
    if rules.looks_refused != 0 {
        let at = base + rules.looks_refused as usize;
        let hook = looks_refused as *const () as usize;
        // SAFETY: a call in the mapped host image, per the manifest; the engine has not run it yet.
        unsafe { crate::frame::redirect_call(base, at, hook, &ENDS_WITHOUT_LOOKS) };
    }
    if rules.room != 0 {
        detour(
            rules.room,
            rules.room_prologue,
            look as *const () as usize,
            &LOOK,
        );
    }
    let t = &rules.terrain;
    if t.build != 0 {
        let hook = prepare_terrain as *const () as usize;
        detour(t.prepare, t.prepare_prologue, hook, &PREPARE_TERRAIN);
        let hook = levels as *const () as usize;
        detour(t.levels, t.levels_prologue, hook, &LEVELS);
    }
    crate::effects::install(base, &rules.effects);
    crate::launch::install(base, &rules.players);
    if no_shell()
        && Speed::FitFont.on()
        && let Some([fit, n, lookup, m]) = rules.fit_font
    {
        detour(fit, n as u8, fit_label as *const () as usize, &FIT_LABEL);
        detour(lookup, m as u8, provider as *const () as usize, &PROVIDER);
    }
    if no_shell() && rules.typesetter[0] != 0 && Speed::Typesetter.on() {
        let [drop, n, ..] = rules.typesetter;
        detour(
            drop,
            n as u8,
            drop_typesetter as *const () as usize,
            &DROP_TYPESETTER,
        );
    }
    if no_shell() && rules.insert_object != 0 && Speed::InsertObjectMenu.on() {
        // SAFETY: just the five-byte call to populate the menu, before the task can run.
        // Studio still releases the model reference and completes the task.
        unsafe { crate::net::patch_code(base + rules.insert_object as usize, &[0x90; 5]) };
    }
    if no_shell() && rules.descriptions[0] != 0 && Speed::Descriptions.on() {
        let [start, member, give, n, find, mark, hidden] = rules.descriptions;
        let _ = MARK.set([member, find, mark].map(|rva| base + rva as usize));
        let hook = descriptions as *const () as usize;
        detour(give, n as u8, hook, &DESCRIPTIONS);
        // SAFETY: the branch becomes a jump of the same distance, and the function that fills the
        // list returns at once. Neither has run yet.
        unsafe {
            crate::net::patch_code(base + start as usize, &[0x90, 0xe9]);
            crate::net::patch_code(base + hidden as usize, &[0xc3]);
        }
    }
    if no_shell() && rules.insert_service != 0 && Speed::InsertServiceDialog.on() {
        // SAFETY: omit the short jump to QListWidget::clear. The dialog's
        // same-model path still releases the shared DataModel passed to it.
        unsafe { crate::net::patch_code(base + rules.insert_service as usize, &[0x90; 2]) };
    }
    if on() {
        let (layout, n) = rules.dock_layout;
        if layout != 0 {
            detour(layout, n, dock_layout as *const () as usize, &DOCK_LAYOUT);
        }
        crate::hits::install(base, rules.gui_tree, rules.screen_gui);
        crate::selection::install(base, rules.selection);
        crate::slides::install(
            base,
            &rules.slides,
            rules.text_measure,
            rules.cursor_indices,
        );
        crate::boards::install(base, rules.boards);
        crate::surfaces::install(base, rules.surfaces);
        if rules.worn_headset != 0 {
            // Nobody wears a headset here. Without a renderer this comes later than in Studio, after
            // the simulated headset has turned VR on, and would turn it off again.
            // SAFETY: a function that returns nothing, which the engine has not run yet.
            unsafe { crate::net::patch_code(base + rules.worn_headset as usize, &[0xc3]) };
        }
        let [end, n, ..] = rules.preload;
        if end != 0 {
            detour(end, n as u8, preloaded as *const () as usize, &PRELOADED);
        }
        let [end, n, ..] = rules.preload_failed;
        if end != 0 {
            detour(end, n as u8, fetched as *const () as usize, &FETCHED);
        }
        let ours = [
            queued::<0> as *const () as usize,
            queued::<1> as *const () as usize,
        ];
        for (([queue, n], ours), native) in rules.drawn_assets.into_iter().zip(ours).zip(&DRAWN) {
            if queue != 0 && rules.is_client != 0 {
                detour(queue, n as u8, ours, native);
            }
        }
        let counts = [
            scene_count::<0> as *const () as usize,
            scene_count::<1> as *const () as usize,
        ];
        for (([get, n], ours), native) in rules.scene_counts.into_iter().zip(counts).zip(&COUNTS) {
            if get != 0 {
                detour(get, n as u8, ours, native);
            }
        }
        let replace = |rva: u32, hook: usize| {
            let mut jump = *b"\xff\x25\0\0\0\0        ";
            jump[6..].copy_from_slice(&hook.to_ne_bytes());
            // SAFETY: a function of its own, longer than this jump, which the engine has not run yet.
            unsafe { crate::net::patch_code(base + rva as usize, &jump) };
        };
        if rules.loaded != 0 {
            replace(rules.loaded, loaded as *const () as usize);
        }
        if rules.render_key != 0 && no_shell() && Speed::RenderKey.on() {
            replace(rules.render_key, render_key as *const () as usize);
        }
        if rules.terrain_row != 0 && no_shell() && Speed::TerrainRows.on() {
            // Studio already has the first index, water pointer and end in rcx, rdx and r9.
            // Give the helper the material in r8, then restore r8's occupancy for the suffix.
            let mut row = [
                0x41, 0x89, 0xd8, // mov r8d, ebx
                0x48, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xd0, // mov rax, address / call rax
                0x48, 0x89, 0xc1, // mov rcx, rax
                0x41, 0x89, 0xd8, 0x41, 0xf7, 0xd8, 0x41, 0xc1, 0xf8, 31, // -material >> 31
                0x48, 0x85, 0xc9, 0x78, 0x6a, 0x66, 0x90, // test rcx, rcx / js mixed / nop
            ];
            row[5..13].copy_from_slice(&(terrain_row as *const () as usize).to_le_bytes());
            if let Some([mixed, suffix]) = rules.terrain_row_exits {
                row[32..].copy_from_slice(&[mixed, 0xeb, suffix]);
            }
            // SAFETY: prep matched all three loops. A negative result jumps to Studio's
            // mixed-row case, otherwise rcx holds the index at which Studio resumes.
            unsafe { crate::net::patch_code(base + rules.terrain_row as usize, &row) };
        }
        if rules.terrain_run != 0 && no_shell() && Speed::TerrainGrid.on() {
            let mut copy = [
                0x48, 0x89, 0xd9, // mov rcx, rbx (grid)
                0x4c, 0x89, 0xfa, // mov rdx, r15 (decoded cells)
                0x48, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, // mov rax, copy_grid
                0xff, 0xd0, 0xeb, 0x2f, // call rax / jump past the row loop
            ];
            copy[8..16].copy_from_slice(&(copy_grid as *const () as usize).to_le_bytes());
            // SAFETY: prep matched the whole decoder. The first row has
            // both buffers ready, after Studio's empty-grid check.
            unsafe { crate::net::patch_code(base + rules.terrain_run as usize + 0xce, &copy) };
        }
        if rules.terrain_run != 0 && no_shell() && Speed::TerrainRuns.on() {
            // Studio counts groups of four in an empty loop before rep stosd, then fills
            // any remainder by hand. Give stosd the full cell count it already has in r9d.
            let run = [
                0x45, 0x8b, 0xc1, // mov r8d, r9d (cells filled)
                0x41, 0x8b, 0xc9, // mov ecx, r9d
                0x49, 0x8b, 0xfa, // mov rdi, r10 (first cell)
                0xeb, 0x18, // jump to mov eax, edx / rep stosd
            ];
            // SAFETY: prep matched the entire decoder. Bounds and alias checks precede this site.
            unsafe { crate::net::patch_code(base + rules.terrain_run as usize, &run) };
        }
        if rules.terrain_prefetch != 0 && no_shell() && !tested() && Speed::TerrainOnDemand.on() {
            // After 30 quiet frames Studio requests even layers the terrain doesn't use.
            // Keep checking each layer so a later edit or camera move still loads it.
            // SAFETY: prep matched the loader's branches. Only the two-byte jump over the
            // usage check is removed before it runs. The atlas path still bypasses it.
            unsafe { crate::net::patch_code(base + rules.terrain_prefetch as usize, &[0x90; 2]) };
        }
        let [cells, _] = rules.terrain_cells;
        if cells != 0 && no_shell() && Speed::TerrainCells.on() {
            detour(
                cells,
                15,
                terrain_cells as *const () as usize,
                &TERRAIN_CELLS,
            );
        }
        if rules.shoot != 0 {
            detour(
                rules.shoot,
                rules.shoot_prologue,
                shoot as *const () as usize,
                &SHOOT,
            );
        }
        let (sleep, n, ..) = rules.light_sleep;
        if sleep != 0 {
            detour(sleep, n, light_sleep as *const () as usize, &LIGHT_SLEEP);
        }
        let m = &rules.moved;
        if m.moved != 0 {
            detour(
                m.moved,
                m.moved_prologue,
                moved as *const () as usize,
                &MOVED,
            );
        }
    }
}

/// Have Studio's scheduler take its renderer off the view of `context`, or build it anew on the view
/// that is there by now.
unsafe fn schedule(context: usize, build: bool) {
    unsafe {
        let throttle = *((context + THROTTLE) as *const usize);
        // In front of them, frame.rs would take these for the end of a test that runs.
        let own = crate::frame::throttle().unwrap_or_else(|| [2, 3].map(|n| method(throttle, n)));
        let change = own[usize::from(build)];
        std::mem::transmute::<usize, extern "C-unwind" fn(usize, u32)>(change)(throttle, 0);
    }
}

unsafe fn swap(view: &View, next: usize) {
    unsafe {
        schedule(view.context, false);
        *(view.context as *mut usize) = next;
        schedule(view.context, true);
    }
}

fn view_of(window: usize) -> Option<&'static mut View> {
    let views = VIEWS.lock().unwrap();
    views
        .iter()
        // SAFETY: leaked stand-ins, used on the main thread.
        .map(|&v| unsafe { &mut *(v as *mut View) })
        .find(|v| v.window == window && (v.context != 0 || v.first != 0))
}

/// Wine's own Direct3D ends the engine with its first frame.
fn can_draw() -> Result<(), String> {
    // SAFETY: a library stays mapped, headers first. Wine marks its own behind the DOS header.
    let wines = unsafe {
        let d3d11 = LoadLibraryA(c"d3d11.dll".as_ptr().cast());
        !d3d11.is_null() && *d3d11.byte_add(0x40).cast::<[u8; 16]>() == *b"Wine builtin DLL"
    };
    if wines {
        return Err(
            "Wine's own Direct3D cannot draw Studio's pictures. It needs the files \
                    dxgi.dll, d3d11.dll, d3d10core.dll and d3d9.dll of DXVK, in Wine's system32 \
                    or beside the engine."
                .into(),
        );
    }
    Ok(())
}

/// A renderer takes the size its window has when it is made. Another size later costs a frame.
fn fit(window: usize) -> Result<(), String> {
    let (width, height) = crate::frame::wanted_size(window).unwrap();
    crate::qt::set_fixed_size(window, width, height)
}

const NO_VIEW: &str = "nothing is open to draw";
/// As when its memory is full, or its driver starts again.
const DEVICE_REFUSED: &str = "the graphics card has no device for another Studio now";

/// Make a view. Studio throws where the graphics card gives it nothing to draw with, and nobody but
/// this would catch that.
///
/// # Safety
/// As `task::completes` says.
unsafe fn make_view(make: impl FnMut()) -> Result<(), String> {
    if unsafe { crate::task::completes(make) } {
        return Ok(());
    }
    Err(refused())
}

fn refused() -> String {
    let code = crate::d3d::REFUSED.load(Relaxed);
    if code == 0
        && let Some(hint) = renium_ipc::linux::vulkan_hint()
    {
        return format!("{DEVICE_REFUSED}. {hint}");
    }
    format!("{DEVICE_REFUSED} ({code:#x})")
}

/// Give the view on `window` its renderer. Main thread, outside a frame.
pub fn attach(window: usize) -> Result<(), String> {
    let view = view_of(window).ok_or(NO_VIEW)?;
    if view.real == 0 && view.first != 0 {
        // SAFETY: the engine's own view of the client's side makes the other, on its main thread.
        unsafe {
            let first = &*(view.first as *const View);
            attach(first.window)?;
            fit(window)?;
            type Another = extern "C-unwind" fn(usize, *const [usize; 5], usize) -> usize;
            let make = *(REAL.load(Relaxed) as *const usize).add(number(ANOTHER));
            let make = std::mem::transmute::<usize, Another>(make);
            let mut real = 0;
            make_view(|| real = make(first.real, &view.place, view.settings))?;
            if real == 0 {
                return Err("Studio made no view of the server's side".into());
            }
            hold_back(real);
            view.real = real;
            // It tells its size as it gets its DataModel.
            measured(real);
            // Without a DataModel, Studio is about to bind it.
            if view.data_model != 0 {
                crate::luau::locked(view.data_model, || bind_real(real, view.shared))?;
            }
        }
    } else if view.real == 0 {
        can_draw()?;
        // SAFETY: the engine's own factory and scheduler, on its main thread.
        unsafe {
            fit(window)?;
            let (surface, mut real) = (view.surface, 0);
            make_view(|| real = real_view(surface))?;
            view.real = real;
            measured(view.real);
            swap(view, view.real);
        }
    } else {
        USES.fetch_add(1, Relaxed);
        return Ok(());
    }
    if view.device[0] != 0 {
        unsafe { real_device::<DEVICE>(view.real, view.device) };
    }
    if view.emulated {
        unsafe { real_emulated(view.real, true) };
    }
    USES.fetch_add(1, Relaxed);
    Ok(())
}

/// Counts what keeps the renderer: a use that began since a release was planned cancels it.
static USES: AtomicU64 = AtomicU64::new(0);
/// The planned release, and the uses up to then.
static RELEASE: Mutex<Option<(Instant, u64)>> = Mutex::new(None);

fn finish_picture(uses: u64, done: bool) {
    let _ = crate::qt::on_main(move || {
        if USES.load(Relaxed) == uses && !crate::frame::wanted() {
            if done {
                release_views();
            }
            crate::frame::finish_picture(done);
        }
    });
}

/// Take the renderer away once nothing has used it for `idle`, or for longer where that was asked for.
pub fn release_after(idle: Duration) {
    if keep_view() {
        return;
    }
    let mut release = RELEASE.lock().unwrap();
    let planned = release.map(|(at, _)| at);
    let at = (Instant::now() + idle).max(planned.unwrap_or_else(Instant::now));
    *release = Some((at, USES.load(Relaxed)));
    if planned.is_some() {
        return;
    }
    std::thread::spawn(|| {
        let mut trimmed = None;
        let uses = loop {
            let mut release = RELEASE.lock().unwrap();
            let (at, uses) = release.unwrap();
            let rest = at.saturating_duration_since(Instant::now());
            if rest.is_zero() {
                *release = None;
                break uses;
            }
            drop(release);
            std::thread::sleep(rest.min(Duration::from_secs(1)));
            // Only once per idle period, after a whole second without another request.
            if rest > Duration::from_secs(2)
                && trimmed != Some(uses)
                && USES.load(Relaxed) == uses
                && crate::window::wine().is_none()
            {
                trimmed = Some(uses);
                finish_picture(uses, false);
            }
        };
        finish_picture(uses, true);
    });
}

/// Shorten the wait after the last picture. A new picture can still cancel the release.
pub fn release_within(delay: Duration) {
    if let Some((at, _)) = &mut *RELEASE.lock().unwrap() {
        *at = (*at).min(Instant::now() + delay);
    }
}

/// A test is over, and with it its pictures and what they kept the renderer for.
pub fn test_over() {
    TEST_COMES.store(false, Release);
    for c in &mut *CAPTURES.lock().unwrap() {
        c.over = c.of_test;
    }
    release_within(Duration::from_secs(10));
    ENDLESS.store(false, Relaxed);
    // The Stop can come in the middle of a gesture.
    crate::touch::allow(f64::INFINITY);
}

fn release_views() {
    let started = Instant::now();
    // The server's side comes after the client's, whose device it uses.
    let views = VIEWS.lock().unwrap().clone();
    for v in views.into_iter().rev() {
        // SAFETY: as in `attach`. The renderer lets go of the view before it dies.
        let v = unsafe { &mut *(v as *mut View) };
        if v.real == 0 {
            continue;
        }
        let real = std::mem::take(&mut v.real);
        unsafe {
            if v.first == 0 {
                swap(v, &raw const *v as usize);
            } else if v.data_model != 0 {
                let _ = crate::luau::locked(v.data_model, || bind_real(real, [0; 2]));
            }
            destroy(real, true);
        }
    }
    // The small shadow textures own the full views. WARP can defer destroying
    // them until a flush, keeping those views and their device alive together.
    crate::frame::flush_device();
    line(format_args!(
        "headless: renderer released in {:?}",
        started.elapsed()
    ));
}

// ---------------------------------------------------------------------------------------
// Another graphics device.

/// Studio's view, and what it was told once and its successor has to know too.
struct Kept {
    view: usize,
    surface: usize,
    context: usize,
    /// The windows of plugins: name, DataModel, and the native window with its scale.
    windows: Vec<(Vec<u8>, usize, [u64; 5])>,
    background: Option<[f32; 4]>,
}

impl Kept {
    fn server_panel_model(&self) -> Option<usize> {
        self.windows
            .iter()
            .find(|p| p.0.starts_with(b"pserv_"))
            .map(|p| p.1)
    }
}

static KEPT: Mutex<Kept> = Mutex::new(Kept {
    view: 0,
    surface: 0,
    context: 0,
    windows: Vec::new(),
    background: None,
});
static MAKE: AtomicUsize = AtomicUsize::new(0);
static STUDIO_ENDS: AtomicUsize = AtomicUsize::new(0);
/// From the loss of the device until there is another view.
static LOST: AtomicBool = AtomicBool::new(false);
/// Where the next view is to be made.
static PLACE: AtomicUsize = AtomicUsize::new(0);

/// A `std::string`: up to 15 bytes in place, or their address; then the length and the room.
type Name = [usize; 4];

unsafe fn bytes(name: *const Name) -> Vec<u8> {
    unsafe {
        let at = if (*name)[3] > 15 {
            (*name)[0] as *const u8
        } else {
            name.cast()
        };
        std::slice::from_raw_parts(at, (*name)[2]).to_vec()
    }
}

unsafe extern "C-unwind" fn add_window(
    view: usize,
    name: *const Name,
    dm: usize,
    at: *const [u64; 5],
) {
    type Add = extern "C-unwind" fn(usize, *const Name, usize, *const [u64; 5]);
    unsafe {
        let f = *(REAL.load(Relaxed) as *const usize).add(number(ADD_WINDOW));
        // It removes one of that name first.
        std::mem::transmute::<usize, Add>(f)(view, name, dm, at);
        let window = (bytes(name), dm, *at);
        KEPT.lock().unwrap().windows.push(window);
        if on() {
            crate::frame::place_panel((*at)[0] as usize);
        }
    }
}

/// A plugin's panel comes while there is no renderer: `attach_panel` tells the next one.
unsafe extern "C-unwind" fn keep_window(
    _: usize,
    name: *const Name,
    dm: usize,
    at: *const [u64; 5],
) {
    // SAFETY: the engine's arguments.
    let window = unsafe { (bytes(name), dm, *at) };
    let hwnd = window.2[0] as usize;
    KEPT.lock().unwrap().windows.push(window);
    crate::frame::place_panel(hwnd);
}

unsafe extern "C-unwind" fn forget_window(view: usize, name: *const Name) {
    // SAFETY: the engine's argument.
    let gone = unsafe { bytes(name) };
    let real = stand_in_of(view).map_or(0, |v| v.real);
    if real != 0 {
        // Its renderer would draw the next panel of that name in this DataModel, which ends.
        // SAFETY: `attach_panel` told it of the panel, and it knows names it was not told.
        unsafe { remove(real, name) };
    }
    let mut kept = KEPT.lock().unwrap();
    let panels = kept.windows.extract_if(.., |w| w.0 == gone);
    let panels: Vec<_> = panels.collect();
    drop(kept);
    let ids = panels
        .iter()
        .filter_map(|w| crate::frame::gone(w.2[0] as usize));
    ids.for_each(panel_closed);
}

/// Nothing more is drawn of a panel that has closed: whoever waits for its picture hears that, and a
/// film is what it has. A panel that is back at once is drawn again.
fn panel_closed(id: String) {
    if !CAPTURES.lock().unwrap().iter().any(|c| c.panel == id) {
        return;
    }
    let _ = crate::qt::on_main(move || {
        if crate::frame::window(&crate::frame::Target::Widget(id.clone())).is_some() {
            let captures = CAPTURES.lock().unwrap();
            let waiting = captures.iter().filter(|c| c.panel == id);
            let waiting: Vec<_> = waiting.map(|c| c.request).collect();
            drop(captures);
            for request in waiting {
                begin(request, &id, 0, 0, 0);
            }
            return;
        }
        let size = crate::frame::panel_size(&id);
        let mut captures = CAPTURES.lock().unwrap();
        let closed: Vec<_> = captures.extract_if(.., |c| c.panel == id).collect();
        drop(captures);
        for mut c in closed {
            crate::frame::forget(c.request);
            // SAFETY: the thread that uses the device of the copies.
            unsafe { c.cut(size, "the panel closed before its picture") };
        }
    });
}

/// Have the renderer of the view on `view` draw the panel on `window` too. Main thread.
pub fn attach_panel(view: usize, window: usize) -> Result<(), String> {
    attach(view)?;
    type Add = extern "C-unwind" fn(usize, *const Name, usize, *const [u64; 5]);
    let mut kept = KEPT.lock().unwrap();
    let panel = kept.windows.iter().rposition(|w| w.2[0] as usize == window);
    let panel = kept.windows.remove(panel.ok_or(NO_VIEW)?);
    drop(kept);
    let (bytes, dm, at) = &panel;
    let name = [bytes.as_ptr() as usize, 0, bytes.len(), bytes.len().max(16)];
    // SAFETY: Studio's own method with the arguments it was called with.
    unsafe {
        let f = *(REAL.load(Relaxed) as *const usize).add(number(ADD_WINDOW));
        let real = view_of(view).ok_or(NO_VIEW)?.real;
        // It removes one of that name first.
        std::mem::transmute::<usize, Add>(f)(real, &name, *dm, at);
    }
    KEPT.lock().unwrap().windows.push(panel);
    Ok(())
}

unsafe extern "C-unwind" fn remove_window(view: usize, name: *const Name) {
    unsafe {
        if on() {
            return forget_window(view, name);
        }
        let gone = bytes(name);
        KEPT.lock().unwrap().windows.retain(|w| w.0 != gone);
        remove(view, name);
    }
}

/// Studio's own method.
unsafe fn remove(view: usize, name: *const Name) {
    unsafe {
        let f = *(REAL.load(Relaxed) as *const usize).add(number(REMOVE_WINDOW));
        std::mem::transmute::<usize, extern "C-unwind" fn(usize, *const Name)>(f)(view, name);
    }
}

unsafe extern "C-unwind" fn clear(view: usize, color: *const [f32; 4]) {
    unsafe {
        KEPT.lock().unwrap().background = Some(*color);
        let f = *(REAL.load(Relaxed) as *const usize).add(number(CLEAR));
        std::mem::transmute::<usize, extern "C-unwind" fn(usize, *const [f32; 4])>(f)(view, color);
    }
}

unsafe extern "C-unwind" fn make(mode: u32, window: usize, settings: usize) -> usize {
    type Make = extern "C-unwind" fn(u32, usize, usize) -> usize;
    type Construct = extern "C-unwind" fn(usize, u32, usize, usize) -> usize;
    unsafe {
        match PLACE.swap(0, Relaxed) {
            0 => std::mem::transmute::<usize, Make>(MAKE.load(Acquire))(mode, window, settings),
            at => {
                let f = BASE.load(Relaxed) + RULES.get().unwrap().construct as usize;
                std::mem::transmute::<usize, Construct>(f)(at, mode, window, settings)
            }
        }
    }
}

/// The frames of a view on another device, and until when they may stay unseen.
static BARE: Mutex<Option<(u32, Instant)>> = Mutex::new(None);

/// Whether the last picture stays: the view has not drawn its content yet.
pub fn bare() -> bool {
    BARE.lock().unwrap().is_some()
}

unsafe fn note_bare(view: usize) {
    let mut bare = BARE.lock().unwrap();
    if let Some((frames, until)) = &mut *bare {
        *frames += 1;
        // What a view needs it asks for as it draws.
        if *frames > 3 && unsafe { settled(view) } || Instant::now() > *until {
            *bare = None;
        }
    }
}

/// Studio's view has no device any more. Studio only marks it (0x5328500) and draws nothing on it
/// from then on; Roblox's player makes another (0x177ba70). So do we: the first two at once, and
/// if they don't last, each further one a second later than the one before.
fn lost(why: &str) {
    static TRIES: Mutex<(u64, Option<Instant>)> = Mutex::new((0, None));
    if LOST.swap(true, Relaxed) {
        return;
    }
    line(format_args!("headless: the graphics device is gone: {why}"));
    std::thread::spawn(|| {
        let mut tries = TRIES.lock().unwrap();
        let lasted = tries.1.is_none_or(|made| made.elapsed().as_secs() >= 5);
        tries.0 = if lasted { 0 } else { tries.0 + 1 };
        if tries.0 == 5 {
            crate::luau::fail(
                0,
                "The graphics device stops whenever the 3D view is drawn. Renium keeps trying. \
                 Your place is whole, and you can save it.",
            );
        }
        std::thread::sleep(Duration::from_secs(tries.0.saturating_sub(1).min(8)));
        let _ = crate::qt::on_main(|| {
            // Studio throws where there is still no device, and hears of its loss again.
            let made = crate::luau::Defer(|| {
                TRIES.lock().unwrap().1 = Some(Instant::now());
                LOST.store(false, Relaxed);
            });
            // SAFETY: the main thread, outside a frame.
            let renewed = unsafe { renew() };
            drop(made);
            if let Err(why) = renewed {
                lost(&why);
            }
        });
    });
}

/// What was made on the dead device in the middle of a frame came to an error. Studio takes it for
/// a damaged installation, says so in a box and ends.
unsafe extern "C-unwind" fn device_error(_: usize, error: usize) {
    type What = extern "C-unwind" fn(usize) -> *const std::ffi::c_char;
    // SAFETY: a std::exception; virtual 1 is its text.
    let what = unsafe {
        std::ffi::CStr::from_ptr(std::mem::transmute::<usize, What>(method(error, 1))(error))
    };
    lost(&what.to_string_lossy());
}

static BIND_REFUSED: AtomicUsize = AtomicUsize::new(0);

/// A view did not take the world of a test, which Studio says in a box over the whole window. Where
/// its device is gone there will be another view, and that one takes the world open then.
unsafe extern "C-unwind" fn bind_refused(this: usize, error: usize) {
    type Tell = extern "C-unwind" fn(usize, usize);
    // SAFETY: both as Studio gave them, a std::exception the second.
    unsafe {
        if crate::frame::device_gone() {
            line(format_args!("headless: the next view takes this world"));
            return device_error(this, error);
        }
        std::mem::transmute::<usize, Tell>(BIND_REFUSED.load(Relaxed))(this, error);
    }
}

static ENDS_WITHOUT_LOOKS: AtomicUsize = AtomicUsize::new(0);

/// Studio ends itself when it gets no texture for a character's looks, whatever the reason. A device
/// that is gone refuses all textures, so that error goes on to `device_error` like the others.
unsafe extern "C-unwind" fn looks_refused(kind: u32, text: *const std::ffi::c_char) {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    type End = extern "C-unwind" fn(u32, *const std::ffi::c_char);
    type Throw = extern "C-unwind" fn(usize, usize);
    // DXGI_ERROR_DEVICE_REMOVED, _HUNG, _RESET and _DRIVER_INTERNAL_ERROR.
    const GONE: [&str; 4] = ["887a0005", "887a0006", "887a0007", "887a0020"];
    // SAFETY: a terminated text, in the handler of its error. There C++ passes the error on by
    // throwing nothing.
    unsafe {
        let why = std::ffi::CStr::from_ptr(text).to_string_lossy();
        if GONE.iter().any(|code| why.contains(code)) {
            let runtime = GetModuleHandleA(c"VCRUNTIME140.dll".as_ptr().cast());
            if let Some(throw) = GetProcAddress(runtime, c"_CxxThrowException".as_ptr().cast()) {
                line(format_args!("headless: {why}"));
                drop(why);
                std::mem::transmute::<unsafe extern "system" fn() -> isize, Throw>(throw)(0, 0);
                return;
            }
        }
        std::mem::transmute::<usize, End>(ENDS_WITHOUT_LOOKS.load(Relaxed))(kind, text);
    }
}

static TAKE_OUT: AtomicUsize = AtomicUsize::new(0);

/// A view takes its own object out of the place it leaves. It has none yet when its device went
/// while it was still coming to that place, and Studio does not ask.
unsafe extern "C-unwind" fn take_out(object: *const usize) {
    type TakeOut = extern "C-unwind" fn(*const usize);
    // SAFETY: the engine's own job and what it posted with it.
    unsafe {
        if *object != 0 {
            std::mem::transmute::<usize, TakeOut>(TAKE_OUT.load(Relaxed))(object);
        }
    }
}

/// Make another view in the place of Studio's: the engine holds its address in many places.
unsafe fn renew() -> Result<(), String> {
    if on() {
        // As after a capture, and again for one that goes on.
        release_views();
        crate::frame::forget_device();
        if crate::frame::wanted() || !CAPTURES.lock().unwrap().is_empty() {
            // Not the view of the last frame, which can have closed with its test.
            match crate::frame::on_view().and_then(|(_, window)| attach(window)) {
                Err(e) if e.starts_with(DEVICE_REFUSED) => {
                    // A picture under way at the loss waits for a frame, and none comes.
                    let now = Instant::now();
                    fail_captures(|c| c.saved == 0 && now >= c.wait_until, &e);
                    return Err(e);
                }
                Err(e) => line(format_args!("headless: no view gets the new device: {e}")),
                Ok(()) => {}
            }
        }
        return Ok(());
    }
    // The next view takes the memory of this one, which Studio goes on asking, as when a test starts.
    // It stays until there is a device.
    let _spare = crate::d3d::spare_device().ok_or_else(refused)?;
    /// The view is gone, and another one could not be made.
    static GONE: AtomicBool = AtomicBool::new(false);
    let started = Instant::now();
    let (view, surface, context, windows, background) = {
        let mut k = KEPT.lock().unwrap();
        let windows = std::mem::take(&mut k.windows);
        (k.view, k.surface, k.context, windows, k.background)
    };
    crate::frame::renewing(true);
    let renewed = crate::luau::Defer(|| crate::frame::renewing(false));
    unsafe {
        if !GONE.swap(true, Relaxed) {
            schedule(context, false);
            destroy(view, false);
        }
        crate::frame::forget_device();
        PLACE.store(view, Relaxed);
        let made = make_view(|| _ = create_view(surface));
        if made.is_err() {
            PLACE.store(0, Relaxed);
            KEPT.lock().unwrap().windows.extend(windows);
            return made;
        }
        GONE.store(false, Relaxed);
        for (name, dm, at) in &windows {
            add_window(view, &[name.as_ptr() as usize, 0, name.len(), 16], *dm, at);
        }
        if let Some(color) = &background {
            clear(view, color);
        }
        schedule(context, true);
    }
    crate::effects::renewed();
    *BARE.lock().unwrap() = Some((0, Instant::now() + Duration::from_secs(1)));
    drop(renewed);
    if !tested() {
        WHOLE.store(0, Relaxed);
        crate::luau::reply(0, renium_ipc::Message::Unsettled);
    }
    line(format_args!(
        "headless: another view with {} windows in {:?}",
        windows.len(),
        started.elapsed()
    ));
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Captures.

struct Capture {
    request: u64,
    /// The panel it is of, or empty.
    panel: String,
    answer: Arc<Answer>,
    path: std::path::PathBuf,
    /// More than one frame was asked for.
    numbered: bool,
    /// The recording has sound, since then.
    sound: bool,
    heard: Option<Instant>,
    frames: u32,
    interval: Duration,
    linger: Duration,
    started: Instant,
    deadline: Instant,
    wait_for_progress: bool,
    /// Until then a test that just started can still bring its view.
    wait_until: Instant,
    /// Frames drawn in a row with everything loaded, of which the first may still show the
    /// state before it.
    settled: u32,
    /// How many files and meshes are still to come, and since when and how many frames.
    left: u64,
    since: Instant,
    still: u32,
    round: Round,
    saved: u32,
    /// When to report the next recorded frame to the driver.
    report: Instant,
    /// Frames drawn since the first that counts, which had everything loaded or not.
    drawn: u32,
    loaded: bool,
    next: Instant,
    presented: Instant,
    full_frame: Duration,
    /// Frames the graphics card may still work on, the oldest first, and textures for more.
    copies: VecDeque<Copy>,
    spare: Vec<Staging>,
    /// It is of a test in this program, and that test is over.
    of_test: bool,
    over: bool,
}

/// Goes out when the capture is over and all its files are written.
struct Answer {
    request: u64,
    captured: OnceLock<renium_ipc::Captured>,
    sound: OnceLock<(crate::sound::Tape, Duration)>,
    failed: Arc<OnceLock<String>>,
    _open: OwnedHandle,
}

/// The event that a program has open until the answers of its captures are out.
fn event(pid: u32) -> String {
    format!("ReniumCaptures{pid}\0")
}

/// Whether that program still has a capture.
pub fn captures(pid: u32) -> bool {
    // SAFETY: a terminated name, and the handle of this call.
    unsafe {
        let event = OpenEventA(SYNCHRONIZE, 0, event(pid).as_ptr());
        !event.is_null() && CloseHandle(event) != 0
    }
}

impl Drop for Answer {
    fn drop(&mut self) {
        // Our own picture, for what a game waits for: nobody hears how it went.
        if self.request == 0 {
            return;
        }
        if let Some(e) = self.failed.get() {
            return crate::luau::fail(self.request, e);
        }
        let Some(mut c) = self.captured.take() else {
            return crate::luau::fail(self.request, "the view drew nothing any more");
        };
        // Even the last frame can fail on a writer thread. Only replace the
        // soundtrack once all of the pictures are on disk.
        if let Some((tape, length)) = self.sound.take() {
            c.sound = match tape.finish(length) {
                Ok(played) => played,
                Err(e) => return crate::luau::fail(self.request, &e),
            };
        }
        crate::luau::reply(self.request, renium_ipc::Message::Captured(c));
    }
}

struct Copy {
    staging: Staging,
    bgra: bool,
    path: std::path::PathBuf,
    drawn: SystemTime,
}

/// A texture the processor can read, and the context it belongs to.
struct Staging {
    texture: usize,
    context: usize,
    size: [u32; 2],
}

impl Drop for Staging {
    fn drop(&mut self) {
        // SAFETY: this owns one reference to each.
        unsafe {
            release(self.texture as Raw);
            release(self.context as Raw);
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        if self.heard.is_some() {
            crate::sound::take(self.request);
        }
        if on() {
            release_after(self.linger);
        } else {
            crate::frame::end();
        }
    }
}

fn no_picture() -> &'static str {
    if crate::worker::leaves() {
        "the player went to another place before the first picture"
    } else {
        "the test was over before its first picture"
    }
}

/// They share the frames of the view.
static CAPTURES: Mutex<Vec<Capture>> = Mutex::new(Vec::new());
/// The DataModel whose viewport is being recorded on every frame.
pub(crate) static FULL_RATE: AtomicUsize = AtomicUsize::new(0);

/// A capture copies the view, or this panel, of an engine that has its windows on.
pub fn films(panel: &str) -> bool {
    !on() && CAPTURES.lock().unwrap().iter().any(|c| c.panel == panel)
}

pub fn filming() -> bool {
    !on() && !CAPTURES.lock().unwrap().is_empty()
}

/// `Message::Capture`: draw until the content on view is loaded, then save `frames` frames. Without a
/// path nothing is kept of them. Beside another it takes the view in the size that one has.
pub fn capture(request: u64, c: &renium_ipc::Capture<'_>) -> Result<(), String> {
    let (width, height) = (c.width, c.height);
    let now = Instant::now();
    {
        let mut captures = CAPTURES.lock().unwrap();
        // Drop stale requests. A viewport capture also takes over the script's draw,
        // so the size of this capture can't survive into the next one.
        captures.retain(|other| {
            (other.request != 0 || !c.panel.is_empty())
                && now < other.next.max(other.deadline) + Duration::from_secs(5)
        });
        let wait_until = now + Duration::from_millis(c.timeout_ms.into());
        SKIES.lock().unwrap().0 = 0;
        captures.push(Capture {
            request,
            panel: c.panel.into(),
            answer: Arc::new(Answer {
                request,
                captured: OnceLock::new(),
                sound: OnceLock::new(),
                failed: Arc::default(),
                // SAFETY: a new handle of our own.
                _open: unsafe {
                    let name = event(std::process::id());
                    OwnedHandle::from_raw_handle(CreateEventA(
                        std::ptr::null(),
                        1,
                        0,
                        name.as_ptr(),
                    ))
                },
            }),
            path: c.path.into(),
            numbered: c.frames > 1,
            sound: c.sound && c.frames > 1,
            heard: None,
            frames: c.frames,
            interval: Duration::from_millis(c.interval_ms.into()),
            linger: Duration::from_millis(c.linger_ms.into()),
            started: now,
            deadline: if on() {
                now + Duration::from_millis(c.loading_ms().into())
            } else {
                wait_until
            },
            wait_for_progress: on() && c.wait_for_progress,
            wait_until,
            settled: 0,
            left: 0,
            since: now,
            still: 0,
            round: Round::new(u64::MAX),
            saved: 0,
            report: now,
            drawn: 0,
            loaded: false,
            next: now,
            presented: now,
            full_frame: Duration::ZERO,
            copies: VecDeque::new(),
            spare: Vec::new(),
            of_test: request != 0 && crate::luau::on_test(),
            over: false,
        });
    }
    if !on() {
        crate::frame::begin();
    }
    let panel = c.panel.to_owned();
    crate::qt::on_main(move || begin(request, &panel, width, height, 100))
}

fn begin(request: u64, panel: &str, width: u32, height: u32, tries: u32) {
    let begun = match (panel, on()) {
        ("", true) => crate::frame::capture(request, width, height),
        ("", false) => crate::frame::film(width, height),
        (_, true) => crate::frame::capture_panel(request, panel, width, height),
        (_, false) => crate::frame::film_panel(panel),
    };
    let Err(e) = begun else { return };
    let mut captures = CAPTURES.lock().unwrap();
    let Some(i) = captures.iter().position(|c| c.request == request) else {
        return;
    };
    // The view of a test that has just begun comes a moment later, and so does a panel just opened.
    let test = crate::luau::play_state() != renium_ipc::PlayState::Stopped;
    let device = e.starts_with(DEVICE_REFUSED);
    if (e == NO_VIEW && test || device) && Instant::now() < captures[i].wait_until
        || e == crate::frame::NOT_SHOWN && tries > 0
    {
        let panel = panel.to_owned();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(if device { 1000 } else { 50 }));
            let again = move || begin(request, &panel, width, height, tries.saturating_sub(1));
            let _ = crate::qt::on_main(again);
        });
        return;
    }
    let _ = captures.remove(i).answer.failed.set(e);
}

/// Studio retries a failed light grid every frame without presenting a picture. Release
/// the request between frames so the next capture can ask for its own size.
pub(crate) fn too_large(w: u32, h: u32) {
    let at = Instant::now();
    let _ = crate::qt::on_main(move || {
        let why = format!(
            "Studio could not make a {w}×{h} texture for this view. Try a smaller picture."
        );
        fail_captures(|c| c.panel.is_empty() && c.started <= at, &why);
    });
}

fn fail_captures(of: impl Fn(&Capture) -> bool, why: &str) {
    let mut captures = CAPTURES.lock().unwrap();
    let failed: Vec<_> = captures.extract_if(.., |c| of(c)).collect();
    drop(captures);
    for c in failed {
        crate::frame::forget(c.request);
        let _ = c.answer.failed.set(why.into());
    }
}

/// `Message::FinishCapture`.
pub fn finish(request: u64) -> bool {
    let now = Instant::now();
    let mut captures = CAPTURES.lock().unwrap();
    let Some(c) = captures.iter_mut().find(|c| c.request == request) else {
        return false;
    };
    (c.frames, c.next, c.deadline) = (c.saved + 1, now, now);
    c.wait_until = now;
    true
}

/// The program ends, as a player's does with its test: its recordings are what they have. Main thread.
pub fn leave() {
    RESIZED.lock().unwrap().answers.clear();
    let captures = std::mem::take(&mut *CAPTURES.lock().unwrap());
    if captures.is_empty() && WAITING.load(Acquire) == 0 {
        return;
    }
    // The server gives a player a second to finish its pictures. Raise priority
    // only until they are on disk.
    // SAFETY: this program's own priority.
    let (process, previous) = unsafe {
        let process = GetCurrentProcess();
        let previous = GetPriorityClass(process);
        SetPriorityClass(process, HIGH_PRIORITY_CLASS);
        (process, previous)
    };
    let size = SIZE.load(Relaxed);
    for mut c in captures {
        crate::frame::forget(c.request);
        // SAFETY: the thread that uses the device of the copies.
        unsafe { c.cut([(size >> 32) as u32, size as u32], no_picture()) };
    }
    while WAITING.load(Acquire) > 0 {
        std::thread::sleep(Duration::from_millis(1));
    }
    // SAFETY: as above. Leave a priority changed by somebody else alone.
    unsafe {
        if GetPriorityClass(process) == HIGH_PRIORITY_CLASS {
            SetPriorityClass(process, previous);
        }
    }
}

/// `ContentProvider:PreloadAsync` downloads images itself instead of waiting for the renderer, which
/// does nothing while no frame is drawn.
fn skip_textures(skip: bool) {
    switch(|rules| rules.skip_textures, skip);
}

static DOCK_LAYOUT: AtomicUsize = AtomicUsize::new(0);

/// Solo restores its client layout asynchronously. Once the program has opened a
/// server panel, that cleanup would remove it even if focus has since switched back.
unsafe extern "C-unwind" fn dock_layout(manager: usize, model: u32) {
    const PLAY_CLIENT: u32 = 1;
    if model == PLAY_CLIENT && KEPT.lock().unwrap().server_panel_model().is_some() {
        return;
    }
    // SAFETY: the dock manager's original method, on the main thread.
    unsafe {
        type Layout = extern "C-unwind" fn(usize, u32);
        std::mem::transmute::<usize, Layout>(DOCK_LAYOUT.load(Acquire))(manager, model);
    }
}

/// Moves a part of the simulated headset, 0 the head, 1 and 2 the hands, in the `VRService` of a test's
/// client. `at` is a rotation, row by row, and a position. On the thread and with the DataModel of a script.
pub fn pose(service: usize, part: u32, at: &[f32; 12]) {
    let pose = RULES.get().map_or(0, |rules| rules.pose as usize);
    if pose != 0 {
        type Pose = unsafe extern "C-unwind" fn(usize, u32, *const [f32; 12], u32);
        // SAFETY: the engine's own function, called as Studio's simulated headset calls it.
        unsafe {
            let pose = std::mem::transmute::<usize, Pose>(BASE.load(Relaxed) + pose);
            // A service listens either to the headset (0) or to the engine's own simulation (1).
            pose(service, part, at, 0);
            pose(service, part, at, 1);
        }
    }
}

static DRAWN: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static OWN: crate::task::Local<()> = crate::task::Local::new();

/// Images that `f` loads are loaded on a test's server too, for the panels of its plugins.
pub fn with_images<T>(f: impl FnOnce() -> T) -> T {
    OWN.with((), f).0
}

// A bare ID can share a Decal or ImageButton texture, even in the same PreloadAsync.
// ImageLabels use a separate cache. A direct download loses that distinction.
static BARE_IDS: Mutex<BTreeSet<(usize, u32)>> = Mutex::new(BTreeSet::new());
static TEXTURE_IDS: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());
static INVALID_IMAGE: crate::task::Local<()> = crate::task::Local::new();

/// `ContentProvider:PreloadAsync` leaves images and ids without a class to the renderer, and is told
/// here that it does not. Studio has none for a test's server, whose script then waits for good.
unsafe extern "C-unwind" fn queued<const N: usize>(
    provider: usize,
    origin: usize,
    content: usize,
    callback: usize,
    context: usize,
    resume: usize,
    pending: usize,
    kind: usize,
    request: usize,
    label: usize,
) -> bool {
    let client = BASE.load(Relaxed) + RULES.get().map_or(0, |rules| rules.is_client as usize);
    // SAFETY: the engine's own function, which looks for the DataModel above any instance.
    unsafe {
        type IsClient = unsafe extern "C-unwind" fn(usize) -> bool;
        if !OWN.there() && !std::mem::transmute::<usize, IsClient>(client)(provider) {
            return true;
        }
    }
    type Queue = unsafe extern "C-unwind" fn(
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
    ) -> bool;
    // SAFETY: the engine's own function, which takes no more than these.
    unsafe {
        let sent = std::mem::transmute::<usize, Queue>(DRAWN[N].load(Acquire))(
            provider, origin, content, callback, context, resume, pending, kind, request, label,
        );
        // On refusal Studio starts a direct download on return. The completion
        // carries the request number but no longer the weak pointer to the instance.
        if !sent && on() && matches!(*(content as *const u16), 5 | 7) && label as u8 == 0 {
            if word(origin, 8) == 0 {
                BARE_IDS
                    .lock()
                    .unwrap()
                    .insert((provider, *(request as *const u32)));
            } else if let Some(id) = texture_id(&crate::beta_features::string(content + 8)) {
                TEXTURE_IDS.lock().unwrap().insert(id);
            }
        }
        sent
    }
}

static PRELOADED: AtomicUsize = AtomicUsize::new(0);

fn texture_id(id: &str) -> Option<u64> {
    let number = id
        .strip_prefix("rbxassetid://")
        .or_else(|| id.split_once("?id=").map(|p| p.1))?;
    number.split(['&', '#']).next()?.parse().ok()
}

/// Check the texture result before ContentProvider records it and schedules the callback.
unsafe extern "C-unwind" fn preloaded(
    provider: usize,
    result: *mut u32,
    callback: usize,
    context: usize,
    resume: usize,
    pending: usize,
    content: usize,
    kind: usize,
    request: u32,
) -> usize {
    type End = unsafe extern "C-unwind" fn(
        usize,
        *mut u32,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        u32,
    ) -> usize;
    // SAFETY: the completion owns this result. A content id holds its string after the type word.
    unsafe {
        let bare = matches!(*(content as *const u16), 5 | 7)
            && BARE_IDS.lock().unwrap().remove(&(provider, request));
        if *result == 1 && kind == BASE.load(Relaxed) + RULES.get().unwrap().preload[2] as usize {
            let id = crate::beta_features::string(content + 8);
            if INVALID_IMAGE.there()
                || bare
                    && texture_id(&id).is_some_and(|n| !TEXTURE_IDS.lock().unwrap().contains(&n))
            {
                *result = 2;
            }
            if let Some(path) = id.strip_prefix("rbxasset://")
                && let Some((_, ext)) = path.split(['?', '#']).next().unwrap().rsplit_once('.')
                && matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "mp3" | "ogg" | "ttf" | "otf" | "json" | "mesh" | "rbxm" | "rbxmx"
                )
            {
                *result = 2;
            }
        }
        std::mem::transmute::<usize, End>(PRELOADED.load(Acquire))(
            provider, result, callback, context, resume, pending, content, kind, request,
        )
    }
}

static FETCHED: AtomicUsize = AtomicUsize::new(0);

/// Read just the header of Studio's ReadOnlySharedBuffer, like imageData on Mac.
unsafe fn image_data(buffer: usize) -> bool {
    type Read = unsafe extern "C-unwind" fn(usize) -> usize;
    if buffer == 0 {
        return false;
    }
    // SAFETY: the two accessors borrow the buffer for the duration of the callback.
    unsafe {
        let read = |slot| std::mem::transmute::<usize, Read>(method(buffer, slot))(buffer);
        let n = read(1).min(64);
        n != 0 && image::guess_format(std::slice::from_raw_parts(read(2) as *const u8, n)).is_ok()
    }
}

/// The texture manager says why an image did not come, the plain download that it takes here does not.
/// This has Studio say it the same way, for a request without a callback of its own.
unsafe extern "C-unwind" fn fetched(request: usize, result: usize) {
    const FAILED: u32 = 2;
    type Kind = extern "C-unwind" fn() -> usize;
    type Take = unsafe extern "C-unwind" fn(usize, usize);
    let (base, rules) = (BASE.load(Relaxed), RULES.get().unwrap());
    // SAFETY: the request holds the content id and what names its type, and the result its state. What
    // prints only reads them, and copies the id's text.
    unsafe {
        let take = std::mem::transmute::<usize, Take>(FETCHED.load(Acquire));
        if std::mem::transmute::<usize, Kind>(word(request, 0x90))()
            != base + rules.preload[2] as usize
        {
            return take(request, result);
        }
        let status = *((result + 0x20) as *const u32);
        if status == 1
            && matches!(*((request + 0x68) as *const u16), 5 | 7)
            && !image_data(word(result, 0))
        {
            INVALID_IMAGE.with((), || take(request, result));
            return;
        }
        if status == FAILED {
            let id = *((request + 0x68) as *const [usize; 5]);
            let asked = [0, 0, 0, 0, id[0], id[1], id[2], id[3], id[4]];
            let print = base + rules.preload_failed[2] as usize;
            std::mem::transmute::<usize, Take>(print)(asked.as_ptr() as usize, result);
        }
        take(request, result)
    }
}

static COUNTS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static SAMPLE: AtomicBool = AtomicBool::new(false);

/// A game can compare what was drawn in successive frames to choose its lighting.
/// Return Studio's count for the last frame and ask for another one.
unsafe extern "C-unwind" fn scene_count<const N: usize>(stats: usize) -> u32 {
    type Count = extern "C-unwind" fn(usize) -> u32;
    SAMPLE.store(true, Relaxed);
    // SAFETY: the corresponding Stats property getter with its original receiver.
    unsafe { std::mem::transmute::<usize, Count>(COUNTS[N].load(Acquire))(stats) }
}

/// A script waits for an image that only a picture loads.
static ASKED: AtomicBool = AtomicBool::new(false);
/// A script waits for a picture of the game.
static SHOT: AtomicBool = AtomicBool::new(false);
/// The renderer has such a picture to take, and our own draw is for one.
static HANDED: AtomicBool = AtomicBool::new(false);
static FOR_SHOT: AtomicBool = AtomicBool::new(false);
/// Either may be a script of the side that is not on view.
static BOTH: AtomicBool = AtomicBool::new(false);

/// In place of the engine's own.
unsafe extern "C-unwind" fn loaded(image: usize) -> bool {
    type Loaded = extern "C-unwind" fn(usize) -> bool;
    // SAFETY: what the engine's own function does.
    unsafe {
        let texture = word(image, RULES.get().unwrap().texture);
        let drawn =
            texture != 0 && std::mem::transmute::<usize, Loaded>(method(texture, 2))(texture);
        crate::luau::images::loaded(image, drawn, OWN.there())
    }
}

/// Where an `ImageLabel` and an `ImageButton` have the image that `loaded` is asked for.
pub fn images() -> [u32; 2] {
    RULES.get().unwrap().images
}

static SHOOT: AtomicUsize = AtomicUsize::new(0);
/// The pictures scripts asked for, until a renderer is there to hear of it: the `weak_ptr` of their
/// DataModel, and the number.
static SHOTS: Mutex<Vec<([usize; 2], usize)>> = Mutex::new(Vec::new());

/// The engine's own `shoot`. It takes the `weak_ptr` with it.
unsafe fn original_shoot(shot: &mut ([usize; 2], usize)) {
    unsafe {
        std::mem::transmute::<usize, extern "C-unwind" fn(*mut [usize; 2], usize)>(
            SHOOT.load(Acquire),
        )(&mut shot.0, shot.1);
    }
}

fn is_drawn(data_model: usize) -> bool {
    let views = VIEWS.lock().unwrap();
    // SAFETY: stand-ins live while they are listed; the real view in its place has its DataModel.
    let mut views = views.iter().map(|&v| unsafe { (*(v as *const View)).real });
    views.any(|v| v != 0 && unsafe { shown_by(v) } == data_model)
}

unsafe extern "C-unwind" fn shoot(data_model: *const [usize; 2], request: usize) {
    let shot = (unsafe { *data_model }, request);
    SHOTS.lock().unwrap().push(shot);
    SHOT.store(true, Relaxed);
}

/// Their renderer is there now, or their DataModel is gone. One with each picture, as the renderer
/// forgets a wish for the next. Main thread, outside the engine's locks.
fn hand_on_shot() {
    let gone = |[_, count]: [usize; 2]| {
        // SAFETY: the `weak_ptr` keeps its counts: the vftable, then how many hold the DataModel.
        unsafe { &*((count + 8) as *const AtomicU32) }.load(Relaxed) == 0
    };
    // The renderer may only just be there, and its first frames lack the sky, textures and characters.
    let complete = |c: &Capture| c.panel.is_empty() && (c.saved != 0 || c.is_due());
    let complete = CAPTURES.lock().unwrap().iter().any(complete);
    // A renderer can still be attached between pictures. Hand it the request only
    // on a drawing step, when this frame's visibility also applies to the picture.
    let ready = |s: &mut ([usize; 2], usize)| {
        gone(s.0) || complete && DRAW.load(Relaxed) && is_drawn(s.0[0])
    };
    // Not while the list is locked: a script that asks holds its DataModel.
    let shot = SHOTS.lock().unwrap().extract_if(.., ready).next();
    let Some(mut shot) = shot else { return };
    SHOT.store(true, Relaxed);
    HANDED.store(true, Relaxed);
    // A script sees this frame even between the pictures of a recording.
    UNSEEN.store(0, Relaxed);
    // SAFETY: as the engine calls it, with the DataModel locked if there is one.
    unsafe {
        if gone(shot.0) {
            original_shoot(&mut shot);
        } else {
            let _ = crate::luau::locked(shot.0[0], || original_shoot(&mut shot));
        }
    }
}

pub fn ask() {
    ASKED.store(true, Relaxed);
}

/// Whether a script may wait for a picture and we do not hear of it, as `renium-prep` did not find
/// everything in this Studio: for a font, a video, a screenshot or an image.
fn unheard() -> bool {
    let rules = RULES.get().unwrap();
    let heard = [
        rules.video[4],
        rules.view_services[5],
        rules.shoot,
        rules.loaded,
    ];
    heard.contains(&0) || !crate::luau::loads_fonts()
}

/// Draw what a script waits for, but no more than a picture a second for an image: it can be one that
/// never comes. The renderer stays meanwhile.
fn draw_asked() {
    static NEXT: Mutex<Option<Instant>> = Mutex::new(None);
    /// The frames of a draw that a script counts in, and until when the next such draw waits.
    static COUNTED: Mutex<(u32, Option<Instant>)> = Mutex::new((0, None));
    let (now, mut next) = (Instant::now(), NEXT.lock().unwrap());
    let sample =
        SAMPLE.swap(false, Relaxed) && (crate::luau::play_active() || crate::luau::player());
    let mut captures = CAPTURES.lock().unwrap();
    let (frames, rest) = &mut *COUNTED.lock().unwrap();
    if !captures.is_empty() {
        *frames += 1;
        // A game comparing alternate frames needs the ones in between as well.
        // Keep only our own draw going, never extend a user's recording.
        if sample && *frames < 60 && captures.len() == 1 && captures[0].request == 0 {
            captures[0].frames = captures[0].saved + 3;
            // Without a graphics card the game's own steps wait for these frames. It gets three
            // times of what it lost to run freely, as long as the renderer stays.
            let lost = captures[0].started.elapsed();
            let lost = lost.saturating_sub(Duration::from_secs(1) * *frames / 60);
            *rest = Some(now + (lost * 3).min(Duration::from_secs(4)));
        }
        BOTH.fetch_or(SHOT.load(Relaxed) || ASKED.load(Relaxed), Relaxed);
        return;
    }
    drop(captures);
    *frames = 0;
    let sample = sample && rest.is_none_or(|rest| rest < now);
    let shots = !SHOTS.lock().unwrap().is_empty();
    let ask = SHOT.swap(false, Relaxed)
        || next.is_none_or(|next| next < now) && (ASKED.swap(false, Relaxed) || shots || unheard());
    BOTH.store(ask, Relaxed);
    if ask || sample {
        *next = Some(now + Duration::from_secs(1));
        FOR_SHOT.store(HANDED.swap(false, Relaxed) || shots, Relaxed);
        // SAFETY: stand-ins live while they are listed.
        let real = |&v: &usize| unsafe { (*(v as *const View)).real != 0 };
        let timeout_ms = match shots {
            false => 5000,
            // What a renderer still has from the last picture is soon complete again.
            true if VIEWS.lock().unwrap().iter().any(real) => 1000,
            true => 30_000,
        };
        let _ = capture(
            0,
            &renium_ipc::Capture {
                path: "",
                width: 0,
                height: 0,
                frames: 1,
                interval_ms: 0,
                timeout_ms,
                linger_ms: 5000,
                ..Default::default()
            },
        );
    }
}

/// Whether a game's pointer shows. The engine hides it until a mouse is used, and a move from
/// `VirtualInputManager` is not one to it.
pub fn pointer(shows: bool) {
    switch(|rules| rules.hide_pointer, !shows);
}

/// The view is to take the keyboard for a test that comes on it.
static TEST_COMES: AtomicBool = AtomicBool::new(false);

/// Studio's view takes the keyboard when a test comes on it, which a game hears as `WindowFocused`.
/// Where the player of a test goes to another place, Studio connects the view with that one only after
/// its client has loaded.
pub fn test_comes() {
    TEST_COMES.store(true, Release);
}

/// Whether what the view hears goes to a place. Main thread.
fn connected(window: usize) -> bool {
    let input = RULES.get().unwrap().view_input as usize;
    let view = crate::qt::find(window);
    // SAFETY: a member of the live widget, per the manifest.
    view != 0 && (input == 0 || unsafe { *((view + input) as *const usize) } != 0)
}

/// The view takes the keyboard.
pub fn focus() {
    let _ = crate::qt::on_main(|| {
        let view = crate::qt::find(ON_VIEW.load(Relaxed));
        let focus = renium_ipc::PluginInputEvent::Focus(true);
        if let Err(e) = crate::plugins::input(view, focus, "") {
            line(format_args!("headless: the view has no focus: {e}"));
        }
    });
}

/// Set a switch of the engine's own.
fn switch(of: fn(&Rules) -> u32, on: bool) {
    let at = of(RULES.get().unwrap());
    if at != 0 {
        let at = (BASE.load(Relaxed) + at as usize) as *mut bool;
        // SAFETY: its byte in the mapped host image, per the manifest.
        unsafe { AtomicBool::from_ptr(at) }.store(on, Relaxed);
    }
}

/// The engine is about to step a frame, with the viewport of `window` on view. Main thread, outside
/// the engine's locks.
pub fn before_frame(wanted: bool, quiet: bool, window: usize) {
    use renium_ipc::PlayState::{Starting, Stopped};
    let state = crate::luau::play_state();
    // Nobody sees the place while a test starts, but the start would wait for its pictures.
    let quiet = quiet || state == Starting && Speed::EmptyView.on();
    DRAW.store(wanted || !quiet && !on(), Relaxed);
    if !on() {
        if RULES.get().is_some() && !tested() {
            skip_textures(state == Stopped);
        }
        return;
    }
    crate::plugins::note_main_thread();
    ON_VIEW.store(window, Relaxed);
    if TEST_COMES.load(Acquire) && connected(window) {
        TEST_COMES.store(false, Release);
        focus();
    }
    {
        let mut resized = RESIZED.lock().unwrap();
        // The view of a test that is over has no next frame.
        let late = |(since, _): &(Instant, _)| since.elapsed() > Duration::from_secs(1);
        if resized.window != window || resized.answers.first().is_some_and(late) {
            resized.send();
            resized.window = window;
        }
    }
    // SAFETY: leaked stand-ins; the real view and what it draws with live while it is set.
    let views = VIEWS.lock().unwrap().clone().into_iter();
    let views = views.map(|v| unsafe { &*(v as *const View) });
    // A renderer that lost its device can lack what tells whether all is loaded.
    let views = views.filter(|v| v.real != 0 && v.window == window && !LOST.load(Relaxed));
    wait_for(
        &mut CAPTURES.lock().unwrap(),
        &views.map(|v| v.real).collect::<Vec<_>>(),
    );
    hand_on_shot();
    draw_asked();
}

/// A frame of the view, or of a `panel`, is in `texture`: `None` when no capture waits for one, else
/// whether all have what they need. Main thread.
pub fn drawn(panel: &str, texture: Raw, width: u32, height: u32, bgra: bool) -> Option<bool> {
    let mut captures = CAPTURES.lock().unwrap();
    if !captures.iter().any(|c| c.panel == panel) {
        return None;
    }
    if panel.is_empty() {
        SIZE.store(u64::from(width) << 32 | u64::from(height), Relaxed);
    }
    let other = panel.is_empty() && size().is_some_and(|size| size != (width, height));
    captures.retain_mut(|c| {
        let done = c.panel == panel && c.drawn(texture, [width, height], bgra);
        if done && other {
            let mut resized = RESIZED.lock().unwrap();
            resized.answers.push((Instant::now(), c.answer.clone()));
            resized.back = false;
        }
        !done
    });
    Some(!captures.iter().any(|c| c.panel == panel))
}

/// The answers of pictures in another size than the viewport's. Scripts still see that size until the
/// next frame, and everything on the screen where it stood in it until the one after, which lays it
/// out: who asks for the place of a button right behind the picture would click beside it.
struct Resized {
    window: usize,
    /// The viewport has its own size again, and its interface not yet.
    back: bool,
    answers: Vec<(Instant, Arc<Answer>)>,
}

static RESIZED: Mutex<Resized> = Mutex::new(Resized {
    window: 0,
    back: false,
    answers: Vec::new(),
});

impl Resized {
    fn send(&mut self) {
        if !self.answers.is_empty() {
            let answers = std::mem::take(&mut self.answers);
            // The last owner of an answer sends it, and may first have to finish its sound.
            std::thread::spawn(move || drop(answers));
        }
    }
}

/// Whether such an answer waits for a frame.
pub fn resized() -> bool {
    !RESIZED.lock().unwrap().answers.is_empty()
}

/// A frame has given the viewport of `window` its own size.
fn size_is_back(window: usize) {
    let mut resized = RESIZED.lock().unwrap();
    if resized.window == window && std::mem::replace(&mut resized.back, true) {
        resized.send();
    }
}

/// Pictures on their way into a file, and how many there may be.
static WAITING: AtomicUsize = AtomicUsize::new(0);
const WRITES: usize = 6;
/// Whether the last picture was taken before the engine had finished it.
static UNFINISHED: AtomicBool = AtomicBool::new(false);
/// Whether the last picture of this place gave up on a game that always loads something new.
static ENDLESS: AtomicBool = AtomicBool::new(false);

/// What arrived since the queue was at its shortest, and its longest since then. A place that loads
/// gets it ever shorter. A game that asks for something new all the time only keeps it going round.
struct Round {
    least: u64,
    most: u64,
    came: u64,
    since: Instant,
}

impl Round {
    fn new(left: u64) -> Self {
        Self {
            least: left,
            most: left,
            came: 0,
            since: Instant::now(),
        }
    }

    fn count(&mut self, was: u64, left: u64) {
        if left < self.least {
            *self = Self::new(left);
        } else {
            self.most = self.most.max(left);
            self.came += was.saturating_sub(left);
        }
    }

    /// As much came as was in it at any moment, several times over, and it is no shorter.
    fn is_endless(&self, patience: Duration) -> bool {
        self.came > self.most.saturating_mul(4) && self.since.elapsed() >= patience
    }
}

#[test]
fn only_a_queue_that_gets_no_shorter_is_endless() {
    let after = |counts: &[u64], patience| {
        let mut round = Round::new(u64::MAX);
        let mut was = 0;
        for &left in counts {
            round.count(was, left);
            was = left;
        }
        round.is_endless(Duration::from_secs(patience))
    };
    // As it went for the first pictures of two large games.
    assert!(!after(
        &[2, 306, 211, 52, 12, 20, 5, 40, 7, 18, 3, 1, 2, 1, 0, 1, 0],
        0
    ));
    assert!(!after(&[1, 935, 77, 1, 134, 17, 18, 1, 3, 1, 5, 1, 0], 0));
    let feed = [1, 3, 1, 2, 1, 3].repeat(4);
    assert!(after(&feed, 0));
    assert!(!after(&feed, 20));
}

impl Capture {
    /// One pending file can hide a whole queue of texture uploads. Allow a minute
    /// without a change, and longer when files are still arriving.
    fn is_due(&self) -> bool {
        let now = Instant::now();
        if self.saved != 0 {
            // A draw measures every frame. For a recording allow the next
            // frame at least as much time as the last complete one took.
            return self.answer.failed.get().is_some()
                || self.path.as_os_str().is_empty()
                || now + self.full_frame >= self.next
                || !Speed::HideViews.on();
        }
        let pending = self.left != 0 && on() && self.panel.is_empty();
        let short = self.left == 0 && UNFINISHED.load(Relaxed);
        let patience = Duration::from_secs(if short { 1 } else { 5 });
        // A running game can keep requesting files even after the queue drains.
        let minute = Duration::from_secs(60);
        let idle = now.duration_since(self.since);
        let stalled = idle >= minute || self.left == 0 && self.still >= 15;
        // The line was down before somebody asked for the picture.
        let down = || idle > patience && crate::net::hold::files().0.is_some_and(|t| t >= minute);
        // Many games load all they have at their start, one after the other.
        let endless = Duration::from_secs(if ENDLESS.load(Relaxed) { 1 } else { 20 });
        self.settled >= 3
            || !pending && self.still >= 15 && idle > patience
            || self.wait_for_progress
                && (stalled && now.duration_since(self.started) >= minute
                    || down()
                    || self.round.is_endless(endless))
            || now >= self.deadline
    }

    /// Whether that frame was the last this one needs.
    fn drawn(&mut self, texture: Raw, size: [u32; 2], bgra: bool) -> bool {
        if self.answer.failed.get().is_some() {
            return true;
        }
        // This frame shows the place again.
        if self.over {
            unsafe { self.cut(size, no_picture()) };
            return true;
        }
        let now = Instant::now();
        let visible = UNSEEN.load(Relaxed) == 0;
        if visible {
            self.full_frame = now.duration_since(self.presented);
        }
        self.presented = now;
        let due = visible && now >= self.next && self.is_due();
        self.drawn += u32::from(due || self.saved > 0);
        // A person's game does not wait for the files: its recording leaves a frame out.
        let held = !on() && WAITING.load(Relaxed) + self.copies.len() >= WRITES;
        // SAFETY: the engine's live texture and device, on the thread that uses them.
        let taken = unsafe {
            self.hand_over(false).and_then(|()| {
                if due && !held {
                    let kept = !self.path.as_os_str().is_empty();
                    if kept {
                        self.copy(texture, size, bgra)?;
                    }
                    if self.saved == 0 {
                        // The interval counts from here, not from the request.
                        self.next = now;
                        self.loaded = self.settled >= 3 && !crate::net::hold::files().1;
                        UNFINISHED.store(!self.loaded, Relaxed);
                        let endless = !self.loaded && self.round.is_endless(Duration::ZERO);
                        ENDLESS.store(endless, Relaxed);
                        if self.sound {
                            crate::sound::begin(
                                self.request,
                                &self.path.with_extension("wav"),
                                self.answer.failed.clone(),
                            )?;
                            self.heard = Some(now);
                        }
                    }
                    self.saved += 1;
                    self.next = (self.next + self.interval).max(now);
                    // Report real progress even when drawing can't keep up with the
                    // requested frame rate. A stalled recording sends nothing.
                    if kept && self.saved < self.frames && now >= self.report && no_shell() {
                        crate::luau::reply(self.request, renium_ipc::Message::DrawingPicture);
                        self.report = now + Duration::from_secs(5);
                    }
                }
                if self.saved == self.frames {
                    self.end(size)?;
                }
                Ok(self.saved == self.frames)
            })
        };
        taken.unwrap_or_else(|e| {
            let _ = self.answer.failed.set(e);
            true
        })
    }

    /// Its test is over, or its panel closed: it is what it has, or failed for `why`.
    unsafe fn cut(&mut self, size: [u32; 2], why: &str) {
        let ended = match self.saved {
            0 => Err(why.into()),
            _ => unsafe { self.end(size) },
        };
        if let Err(e) = ended {
            let _ = self.answer.failed.set(e);
        }
    }

    unsafe fn end(&mut self, size: [u32; 2]) -> Result<(), String> {
        // The last picture stays as long as the others.
        if let Some(at) = self.heard.take()
            && let Some(tape) = crate::sound::take(self.request)
        {
            let last = if self.interval.is_zero() {
                Duration::from_millis(1000 / 60)
            } else {
                self.interval
            };
            let _ = self.answer.sound.set((tape, at.elapsed() + last));
        }
        let kept = !self.path.as_os_str().is_empty();
        let _ = self.answer.captured.set(renium_ipc::Captured {
            width: size[0],
            height: size[1],
            frames: if kept { self.saved } else { self.drawn },
            settled: self.loaded,
            ms: self.started.elapsed().as_millis() as u32,
            sound: false,
        });
        unsafe { self.hand_over(true) }
    }

    /// Let the graphics card copy `texture`, which costs the engine nothing.
    unsafe fn copy(&mut self, texture: Raw, size: [u32; 2], bgra: bool) -> Result<(), String> {
        let path = if !self.numbered {
            self.path.clone()
        } else {
            let stem = self.path.file_stem().unwrap_or_default().to_string_lossy();
            self.path
                .with_file_name(format!("{stem}-{:05}.png", self.saved))
        };
        // A still waits for the pixels on this frame anyway. Where the processor draws,
        // read it a strip at a time instead of keeping a second full-size texture in RAM.
        let [width, height] = size;
        const ROWS: u32 = 128;
        if self.frames == 1 && height > ROWS && LEAVES_OUT.load(Relaxed) {
            let copy = Copy {
                staging: unsafe { staging(texture, [width, ROWS], bgra) }?,
                bgra,
                path,
                drawn: SystemTime::now(),
            };
            let mut pixels = Vec::new();
            room(&mut pixels, size)?;
            let (ctx, dst) = (copy.staging.context as Raw, copy.staging.texture as Raw);
            // SAFETY: ID3D11DeviceContext::CopySubresourceRegion is slot 46. The box
            // fits the source and the strip, which is unmapped between copies.
            unsafe {
                type Region =
                    extern "system" fn(Raw, Raw, u32, u32, u32, u32, Raw, u32, *const u32);
                let region = std::mem::transmute::<usize, Region>(slot(ctx, 46));
                for y in (0..height).step_by(ROWS as usize) {
                    let end = (y + ROWS).min(height);
                    let area = [0, y, 0, width, end, 1];
                    region(ctx, dst, 0, 0, 0, 0, texture, 0, area.as_ptr());
                    copy.staging.read(true, end - y, &mut pixels)?;
                }
            }
            write(pixels, size, &copy, self);
            return Ok(());
        }
        self.spare.retain(|s| s.size == size);
        let staging = match self.spare.pop() {
            Some(s) => s,
            None => unsafe { staging(texture, size, bgra) }?,
        };
        // SAFETY: ID3D11DeviceContext::CopyResource is slot 47, Flush 111.
        unsafe {
            let context = staging.context as Raw;
            std::mem::transmute::<usize, extern "system" fn(Raw, Raw, Raw)>(slot(context, 47))(
                context,
                staging.texture as Raw,
                texture,
            );
            if on() {
                // Nothing presents this frame: the card would begin only with the next one's commands.
                std::mem::transmute::<usize, extern "system" fn(Raw)>(slot(context, 111))(context);
            }
        }
        self.copies.push_back(Copy {
            staging,
            bgra,
            path,
            drawn: SystemTime::now(),
        });
        Ok(())
    }

    /// Bring the copies that are ready into their files, or `all` of them.
    unsafe fn hand_over(&mut self, all: bool) -> Result<(), String> {
        while let Some(copy) = self.copies.front() {
            let wait = all || self.copies.len() >= WRITES;
            let mut pixels = Vec::new();
            let size = copy.staging.size;
            if !unsafe { copy.staging.read(wait, size[1], &mut pixels) }? {
                break;
            }
            let copy = self.copies.pop_front().unwrap();
            write(pixels, size, &copy, self);
            self.spare.push(copy.staging);
        }
        Ok(())
    }
}

/// Before a frame, so that the last one is in its file early: whoever reads a film while it runs ends
/// it with the pictures that are there.
///
/// # Safety
/// On the thread that uses the device.
unsafe fn hand_over_finished() {
    for c in CAPTURES.lock().unwrap().iter_mut() {
        if let Err(e) = unsafe { c.hand_over(false) } {
            let _ = c.answer.failed.set(e);
        }
    }
}

/// A person's recording gives way to the engine drawing its next frame. Headless, somebody waits for
/// the file and ends a film with the pictures that are there. A picture takes a few milliseconds, but
/// where the processor draws and several engines share it, its turn came seconds later.
fn write(pixels: Vec<[u8; 4]>, [width, height]: [u32; 2], copy: &Copy, capture: &Capture) {
    let answer = capture.answer.clone();
    let priority = if no_shell() {
        THREAD_PRIORITY_ABOVE_NORMAL
    } else {
        THREAD_PRIORITY_BELOW_NORMAL
    };
    let (path, drawn, bgra) = (copy.path.clone(), copy.drawn, copy.bgra);
    let write = move || {
        // SAFETY: this thread's own priority. The pool serves both kinds of request.
        unsafe { SetThreadPriority(GetCurrentThread(), priority) };
        // Consuming the four-byte pixels lets collect reuse the frame's allocation for RGB.
        let pixels = pixels
            .into_iter()
            .map(|[r, g, b, _]| if bgra { [b, g, r] } else { [r, g, b] })
            .collect::<Vec<_>>()
            .into_flattened();
        let save = || -> Result<(), Box<dyn std::error::Error>> {
            let image = image::RgbImage::from_raw(width, height, pixels).ok_or("short frame")?;
            let kind = image::ImageFormat::from_path(&path)?;
            let part = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(&path))?;
            let mut writer = std::io::BufWriter::new(part);
            image.write_to(&mut writer, kind)?;
            let part = writer.into_inner()?;
            // A film takes its time from its files.
            part.as_file().set_modified(drawn)?;
            part.into_temp_path().persist(&path)?;
            Ok(())
        };
        if answer.failed.get().is_none()
            && let Err(e) = save()
        {
            let _ = answer.failed.set(format!("{}: {e}", path.display()));
        }
        // `leave` goes once nothing waits: the last one has answered by then.
        drop(answer);
        WAITING.fetch_sub(1, Release);
    };
    WAITING.fetch_add(1, Relaxed);
    type Write = Box<dyn FnOnce() + Send>;
    static WRITERS: OnceLock<SyncSender<Write>> = OnceLock::new();
    let _ = WRITERS
        .get_or_init(|| {
            let (tx, rx) = sync_channel::<Write>(WRITES);
            let rx = Arc::new(Mutex::new(rx));
            for _ in 0..3 {
                let rx = rx.clone();
                std::thread::spawn(move || {
                    loop {
                        let next = rx.lock().unwrap().recv();
                        let Ok(write) = next else { break };
                        write();
                    }
                });
            }
            tx
        })
        .send(Box::new(write));
}

/// A new texture like `like` that the processor can read.
unsafe fn staging(like: Raw, size: [u32; 2], bgra: bool) -> Result<Staging, String> {
    use crate::d3d::HRESULT;
    let null = std::ptr::null_mut::<core::ffi::c_void>;
    // SAFETY: ID3D11DeviceChild::GetDevice is slot 3, ID3D11Device::CreateTexture2D 5 and
    // GetImmediateContext 40.
    unsafe {
        type Get = extern "system" fn(Raw, *mut Raw);
        let (mut device, mut context, mut texture) = (null(), null(), null());
        std::mem::transmute::<usize, Get>(slot(like, 3))(like, &mut device);
        // D3D11_USAGE_STAGING, D3D11_CPU_ACCESS_READ.
        let format = if bgra { 87 } else { 28 };
        let desc = [size[0], size[1], 1, 1, format, 1, 0, 3, 0, 0x20000, 0];
        type CreateTexture = extern "system" fn(Raw, *const u32, *const u8, *mut Raw) -> HRESULT;
        let hr = std::mem::transmute::<usize, CreateTexture>(slot(device, 5))(
            device,
            desc.as_ptr(),
            std::ptr::null(),
            &mut texture,
        );
        if hr >= 0 {
            std::mem::transmute::<usize, Get>(slot(device, 40))(device, &mut context);
        }
        release(device);
        if hr < 0 {
            return Err(format!("no memory to read the frame back ({hr:#x})"));
        }
        Ok(Staging {
            texture: texture as usize,
            context: context as usize,
            size,
        })
    }
}

/// The largest picture takes a gigabyte. Without it only the picture fails, not Studio.
fn room(pixels: &mut Vec<[u8; 4]>, [width, height]: [u32; 2]) -> Result<(), String> {
    (pixels.try_reserve_exact(width as usize * height as usize))
        .map_err(|_| format!("no memory for a {width}×{height} picture"))
}

impl Staging {
    /// Append the first `rows` rows, returning false if the graphics card is still drawing.
    unsafe fn read(&self, wait: bool, rows: u32, out: &mut Vec<[u8; 4]>) -> Result<bool, String> {
        const STILL_DRAWING: i32 = 0x887a000a_u32 as i32;
        const DO_NOT_WAIT: u32 = 0x100000;
        let (context, texture) = (self.context as Raw, self.texture as Raw);
        let (width, height) = (self.size[0] as usize, rows as usize);
        // SAFETY: ID3D11DeviceContext::Map is slot 14, Unmap 15.
        unsafe {
            let mut mapped = (std::ptr::null::<u8>(), 0u32, 0u32);
            type Map = extern "system" fn(
                Raw,
                Raw,
                u32,
                u32,
                u32,
                *mut (*const u8, u32, u32),
            ) -> crate::d3d::HRESULT;
            let flags = if wait { 0 } else { DO_NOT_WAIT };
            let map = std::mem::transmute::<usize, Map>(slot(context, 14));
            match map(context, texture, 0, 1, flags, &mut mapped) {
                STILL_DRAWING if !wait => return Ok(false),
                hr if hr < 0 => return Err(format!("reading the frame back failed ({hr:#x})")),
                _ => {}
            }
            let room = room(out, [self.size[0], rows]);
            for y in 0..if room.is_ok() { height } else { 0 } {
                let row = mapped.0.add(y * mapped.1 as usize);
                out.extend_from_slice(std::slice::from_raw_parts(row.cast::<[u8; 4]>(), width));
            }
            std::mem::transmute::<usize, extern "system" fn(Raw, Raw, u32)>(slot(context, 15))(
                context, texture, 0,
            );
            room.map(|()| true)
        }
    }
}
