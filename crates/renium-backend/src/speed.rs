//! Every change the bridge makes to the engine only to save time, memory or CPU, and the one
//! switch that leaves each out.
//!
//! `RENIUM_ENGINE_OFF` holds names from `NAMES` separated by commas, or `all`. The engine then
//! runs that part as Studio does, so one run rules a suspected change out. Unset, nothing
//! differs. An unknown name is a fault: a typing error must not look like a ruled-out change.
use std::sync::OnceLock;

macro_rules! speeds {
    ($($(#[$doc:meta])* $variant:ident = $name:literal,)*) => {
        #[derive(Clone, Copy)]
        pub enum Speed { $($(#[$doc])* $variant,)* }
        const NAMES: &[&str] = &[$($name),*];
    };
}

speeds! {
    /// frame.rs: hold the engine's update event, and with it every step, while nothing is pending.
    IdleGate = "idle-gate",
    /// beat.rs: raise only the signals of a step while listeners are all that wait for one.
    LightSteps = "light-steps",
    /// plugins.rs `park`: stop the engine's Windows timers, timed waits and audio client while held.
    ThreadPark = "thread-park",
    /// qt.rs: stop the periodic multimedia timers of 20 ms or less while held.
    FastTimers = "fast-timers",
    /// qt.rs: keep the viewport's parents as Qt widgets without native windows.
    ChildWindows = "child-windows",
    /// net.rs `web_wait`: look after open web requests when there is something to do, not every ms.
    /// sockets.rs: leave their sockets watched between two looks.
    WebWait = "web-wait",
    /// sockets/delivery.rs: ask for files again when the connection they should come by goes silent.
    SilentFiles = "silent-files",
    /// net/hold.rs: requests wait for a broken line to come back instead of failing.
    /// sockets/delivery.rs: a connection nobody confirms any more ends after ten seconds.
    BrokenLine = "broken-line",
    /// net/share.rs: files that take long come over several connections. Needs `broken-line`.
    FileConnections = "file-connections",
    /// sockets.rs: keep what the engine's network loop sends to its own process in memory.
    Loopback = "loopback",
    /// sockets/relay.rs: share local server datagrams with headless players on Wine.
    PlayerDatagrams = "player-datagrams",
    /// debug_text.rs: the log goes to a debugger only while one is there.
    DebugText = "debug-text",
    /// fs.rs: remember which registry keys the engine has open and which its own copy lacks.
    RegistryKeys = "registry-keys",
    /// fs.rs: reuse file attributes for scripts and models shipped with the engine.
    AssetInfo = "asset-info",
    /// fs.rs: let the headless editor look up three batches of asset locations at once.
    AssetBatches = "asset-batches",
    /// fs.rs: keep saved material textures unless the alpha mode beta was chosen.
    MaterialPacks = "material-packs",
    /// window.rs: under Wine, no window in front is an answer for one tick.
    InFront = "in-front",
    /// frame.rs, headless.rs: hide unused views and skip unseen passes between recorded frames.
    HideViews = "hide-views",
    /// frame.rs, plugins.rs: return heap, driver and per-thread memory when the engine goes quiet.
    Trim = "trim",
    /// d3d_shader.rs: create a pack shader at its first bind.
    LazyShaders = "lazy-shaders",
    /// d3d_tile/atlas.rs: allocate the local shadow atlas at first use.
    ShadowAtlas = "shadow-atlas",
    /// d3d_tile.rs: upload changed rows directly from the texture atlas.
    AtlasUpload = "atlas-upload",
    /// d3d_tile.rs: upload changed pixels directly from dynamic images.
    DynamicUpload = "dynamic-upload",
    /// d3d.rs: create the D3D11 device on a thread during startup.
    Prewarm = "prewarm",
    /// window.rs, and the shell's launch.rs: mimalloc's options.
    Mimalloc = "mimalloc",
    /// window.rs: reuse pages while Solo starts during the previous test's cleanup.
    RestartPages = "restart-pages",
    /// frame.rs: commit STM fiber stacks as they grow.
    LazyStacks = "lazy-stacks",
    /// frame.rs: no `DataModelPatch.rbxm` preload in Edit.
    PatchPreload = "patch-preload",
    /// patch.rs: both copies of a test read `DataModelPatch.rbxm` at once.
    PlayPatches = "play-patches",
    /// patch.rs: the text of Studio's own scripts comes unpacked from one read-only file, for both
    /// copies of a test and for all engines.
    PatchText = "patch-text",
    /// content.rs: the fonts of Studio's folder are its files, which all engines share.
    Content = "content",
    /// pools.rs: the engine's pools of a fixed size are full from the start, and it asks its allocator.
    FixedPools = "fixed-pools",
    /// pools.rs: less room for statistics, packets and mice, and no text of settings after the start.
    Room = "room",
    /// pools.rs: the table of colliding pairs doubles when it is full, however large it is.
    Pairs = "pairs",
    /// unknown.rs: a setting that Studio doesn't know becomes an object once something asks for it.
    Unknown = "unknown-settings",
    /// gui_events.rs: wait for a server listener before watching a GUI event.
    GuiEvents = "gui-events",
    /// counters.rs: the start does not wait for the answers to Studio's counters.
    Counters = "counters",
    /// shapes.rs: each old collision shape of a place is converted once, on several threads.
    Shapes = "shapes",
    /// patch/tree.rs: a test reads what is in a package of Studio's own scripts once something
    /// looks there.
    PatchTree = "patch-tree",
    /// patch/tree.rs: read the player's interface packages while Studio makes the test.
    PatchClient = "patch-client",
    /// texts.rs: the English texts of Studio's interface come from one read-only file.
    StudioText = "studio-text",
    /// place_text.rs: write each XML element as Studio makes it.
    PlaceText = "place-text",
    /// play_place.rs: the place is written for a test while the test's copies are being made.
    PlayPlace = "play-place",
    /// play_place.rs: the server reads it while it is still being written.
    PlayStream = "play-stream",
    /// frame.rs: no gamepad initialisation before a gamepad is there.
    LazyGamepad = "lazy-gamepad",
    /// window.rs: keep Studio's instance counter mapped.
    InstanceCounter = "instance-counter",
    /// window.rs: limit Qt's font list and reuse Windows glyph widths for one tick.
    Fonts = "fonts",
    /// luau/fonts.rs: share the packaged fallback font files between engines.
    FontFiles = "font-files",
    /// qt.rs: no Direct3D 9 probe.
    D3d9 = "d3d9",
    /// qt.rs: start in the bundle's folder by its plain name, which Windows does not probe as a share.
    PlainCwd = "plain-cwd",
    /// qt.rs: no images for the hidden Qt start page, and no animation in headless Studio.
    StartImages = "start-images",
    /// qt.rs: the headless test server and players use the application style for hidden Qt widgets.
    PlayerStyles = "player-styles",
    /// qt.rs: leave device and keyboard artwork undecoded in headless Studio.
    DeviceFrames = "device-frames",
    /// qt.rs: no updates to the hidden Qt Output.
    HiddenOutput = "hidden-output",
    /// frame.rs: no mirror of Stats in the hidden Diagnostics view.
    DiagnosticsView = "diagnostics-view",
    /// qt.rs: delete a closed place's leftover Qt widgets.
    ReapWidgets = "reap-widgets",
    /// launch.rs: the crash handler runs without its periodic timers.
    CrashTimers = "crash-timers",
    /// luau/language.rs: no script analysis before the first script is opened.
    LanguageService = "language-service",
    /// luau/language.rs: check open scripts until Script Analysis or a plugin asks for all scripts.
    OpenScripts = "open-scripts",
    /// processes.rs: one list of the running programs for the whole start.
    ProcessList = "process-list",
    /// luau/bytecode.rs: the backend's own services are compiled once, beside the engine's start.
    ServiceBytecode = "service-bytecode",
    /// luau/bytecode.rs: a test's scripts are compiled beside its start, once for both its copies.
    TestBytecode = "test-bytecode",
    /// patch.rs: compile the test's scripts from the place Studio reads for the server.
    TestSources = "test-sources",
    /// patch/source/hulls.rs: build collision shapes beside the rest of the test load.
    TestHulls = "test-hulls",
    /// luau/bytecode/players.rs: let each joining player use the server's compiled scripts.
    PlayerBytecode = "player-bytecode",
    /// patch/source.rs: share samples decoded after the players are invited.
    LateSamples = "late-samples",
    /// luau/bytecode.rs: the scripts of the local plugins are compiled while a place loads.
    PluginBytecode = "plugin-bytecode",
    /// net.rs: the engine's first questions to Roblox are asked ahead by who starts it.
    FirstAnswers = "first-answers",
    /// headless.rs: no picture before a place is there.
    EmptyView = "empty-view",
    /// headless.rs: use wide integer arithmetic for the renderer's geometry keys.
    RenderKey = "render-key",
    /// headless.rs: load requested levels in one texture pack together.
    MipLevels = "mip-levels",
    /// headless.rs: finish queued terrain while other assets are on their way.
    TerrainFirst = "terrain-first",
    /// headless.rs: classify solid terrain cells with one material lookup per grid.
    TerrainCells = "terrain-cells",
    /// headless.rs: compare terrain rows four cells at a time when loading a place.
    TerrainRows = "terrain-rows",
    /// headless.rs: count an entire row at once when writing a run of identical terrain cells.
    TerrainWrite = "terrain-write",
    /// headless.rs: fill each decoded terrain run in one pass.
    TerrainRuns = "terrain-runs",
    /// headless.rs: copy decoded terrain together and tag only new row tables.
    TerrainGrid = "terrain-grid",
    /// headless.rs: give the worker building initial terrain packets a full frame.
    TerrainQueue = "terrain-queue",
    /// headless.rs: find terrain chunk boundaries without decoding each box twice.
    TerrainLength = "terrain-length",
    /// headless.rs: request terrain textures as the editor needs them.
    TerrainOnDemand = "terrain-on-demand",
    /// headless.rs: Studio's descriptions of the classes are read at their first use.
    Descriptions = "descriptions",
    /// headless.rs: no samples of insertable classes for the hidden menu.
    InsertObjectMenu = "insert-object-menu",
    /// headless.rs: no new list of services for a hidden dialog on every DataModel.
    InsertServiceDialog = "insert-service-dialog",
    /// front.rs: release each test's handler of the hidden Team Create button.
    ConnectionIndicator = "connection-indicator",
    /// front.rs: one connection per document manager for focus and tab changes.
    DocumentSignals = "document-signals",
    /// headless.rs: release the text shaping buffer with its typesetter.
    Typesetter = "typesetter",
    /// headless.rs: share a letter's font lookup between sizes tried for a single TextScaled label.
    FitFont = "fit-font",
    /// headless.rs: reuse one font run between sizes of the same TextScaled label.
    FitRuns = "fit-runs",
    /// headless.rs: reuse a single direction span during the same TextScaled search.
    FitDirections = "fit-directions",
    /// headless.rs: avoid reassigning the same GUI owner to a layout node.
    LayoutOwner = "layout-owner",
    /// headless.rs: check an unchanged line of layout ancestors in one walk.
    LayoutAncestors = "layout-ancestors",
    /// spare.rs: update a layout parent only when the link can change.
    LayoutParent = "layout-parent",
    /// spare.rs: keep the first step of a hierarchy on the stack.
    MoveStack = "move-stack",
    /// shaping.rs: reuse identical short glyph runs within a single UI update.
    Shaping = "shaping",
    /// frame.rs: no labels of the engine's profiler while none of its groups is on.
    ProfilerLabels = "profiler-labels",
    /// frame.rs: let the MicroProfiler release its automatic buffers after Play.
    ProfilerBuffers = "profiler-buffers",
    /// holes.rs: return the memory between the objects that outlive a test.
    Holes = "holes",
    /// holes.rs: keep script flag names together instead of among temporary test objects.
    FlagHeap = "flag-heap",
    /// holes.rs: the same for the other objects that outlive a test.
    KeptHeap = "kept-heap",
    /// frame.rs: no memory for the scheduler's objects that were never used.
    TaskPool = "task-pool",
    /// frame.rs: release free space once the test has settled.
    PlayHoles = "play-holes",
    /// luau.rs: smaller pages in headless tests and separate classes for player coroutines.
    LuauPages = "luau-pages",
    /// luau.rs: collect temporary allocations after loading tools in Edit.
    EditGc = "edit-gc",
    /// luau.rs: a test's client loads Roblox's interface before its garbage is collected.
    ClientGc = "client-gc",
    /// luau.rs: a long test's client collects the garbage of Roblox's interface as Edit does.
    InterfaceGc = "interface-gc",
    /// frame.rs: the place goes on while Studio destroys the copies of the test that ended.
    EditAfterStop = "edit-after-stop",
    /// closing.rs: the next test starts while the engine destroys the server of the last.
    PlayAfterStop = "play-after-stop",
    /// closing.rs: the next test starts while the engine destroys the client of the last.
    PlayBesideClient = "play-beside-client",
    /// launch.rs: the players of a server test load beside their server.
    Players = "players",
    /// launch.rs: a separate player reads Studio's scripts while it waits for the server.
    PlayerPatch = "player-patch",
    /// launch.rs, fs.rs: one player updates the join cache. Small entries stay in SQLite, also in Solo.
    JoinCache = "join-cache",
    /// headless.rs: visit only reference properties when resolving links on a new instance.
    ReferenceProperties = "reference-properties",
    /// headless.rs: use known interface offsets when attaching common instances.
    InstanceCasts = "instance-casts",
    /// headless.rs: the allocation counters always receive zero elapsed time.
    AllocationTime = "allocation-time",
    /// headless.rs: limit contention when a server on Wine prepares a player's initial snapshot.
    JoinTasks = "join-tasks",
    /// shared.rs: give an empty text Studio's ready shared string instead of hashing it.
    EmptyShared = "empty-shared",
    /// fs.rs: let the headless editor download more files at once for the first picture.
    AssetDownloads = "asset-downloads",
    /// headless.rs: draw less often while a picture waits for a few files at a time.
    PictureRest = "picture-rest",
    /// pictures.rs: ask for the original picture at once where Roblox has no converted one.
    PictureRetry = "picture-retry",
    /// launch.rs: the server reads Studio's scripts while it starts up.
    ServerPatch = "server-patch",
    /// launch.rs: start a headless server while Edit saves its place.
    ServerBoot = "server-boot",
    /// launch.rs: let recovery write its copy while the server opens the test place.
    ServerRecovery = "server-recovery",
    /// launch.rs: give the server the editor's live plugin target while the place is saved.
    ServerTarget = "server-target",
    /// worker.rs: compress the server's temporary test copy faster.
    ServerCopy = "server-copy",
    /// worker.rs: write whole byte columns into the place copy's existing buffer.
    PlaceNumbers = "place-numbers",
    /// worker.rs: look up the CPU features used by Zstd once per editor, server or player.
    ZstdCpu = "zstd-cpu",
    /// headless.rs: brief turns for the editor during a starved Windows start.
    Startup = "startup",
    /// plugins.rs `park`: the wake-ups and timers of headless Studio's main thread stay inside it.
    OwnMessages = "own-messages",
}

/// Which are off, in the order of `NAMES`.
type Off = [bool; NAMES.len()];

fn parse(list: &str) -> Result<Off, &str> {
    let mut off = [false; NAMES.len()];
    for n in list.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        match NAMES.iter().position(|&s| s == n) {
            Some(i) => off[i] = true,
            None if n == "all" => off = [true; NAMES.len()],
            None => return Err(n),
        }
    }
    Ok(off)
}

impl Speed {
    pub fn on(self) -> bool {
        static OFF: OnceLock<Off> = OnceLock::new();
        let off = OFF.get_or_init(|| {
            let list = crate::trace::env("RENIUM_ENGINE_OFF").unwrap_or_default();
            if !list.is_empty() {
                crate::trace::line(format_args!("speed: off: {list}"));
            }
            parse(&list).unwrap_or_else(|name| {
                crate::trace::fault(
                    crate::fault::SWITCH,
                    &format!("RENIUM_ENGINE_OFF: {name:?} is not one of {NAMES:?} or all"),
                )
            })
        });
        !off[self as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_parse_by_name() {
        assert_eq!(parse(""), Ok([false; NAMES.len()]));
        let mut two = [false; NAMES.len()];
        two[Speed::Trim as usize] = true;
        two[Speed::IdleGate as usize] = true;
        assert_eq!(parse("trim, idle-gate"), Ok(two));
        assert_eq!(parse("all"), Ok([true; NAMES.len()]));
        assert_eq!(parse("trim,tri"), Err("tri"));
        // No name stands for two of them.
        assert_eq!(parse(&NAMES.join(",")), parse("all"));
    }
}
