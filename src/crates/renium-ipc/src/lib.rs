//! Variant order is part of the ABI. Strings borrow the receive buffer.
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::ops::Deref;
use std::path::{Path, PathBuf};

pub mod audio;
pub mod emulation;
#[cfg(windows)]
pub mod linux;
#[cfg(windows)]
pub mod machine_checks;
pub mod materials;
pub mod patience;

/// Whether this program was started to sign somebody in, so that nobody may be signed in yet.
pub fn signs_in() -> bool {
    std::env::args_os().any(|arg| arg == "--sign-in" || arg == "--add-account")
}

pub const VERSION: u16 = 5;
pub const MAX_PAYLOAD: usize = 1 << 20;
/// Prefix of a headless command. Every call carries a fresh reply id.
pub const HEADLESS_COMMAND: &str = "--[[renium-headless]]";
/// The file, beside a headless engine's logs, with what a session of Team Create that lost its line
/// changed since. It is empty if that was nothing.
pub const TEAM_CHANGES: &str = "team-changes.rbxm";
/// The folder, beside a headless engine's logs, for a copy with the changes that an earlier session of its
/// place left. Opened from there, a place has changes to save from the start.
pub const RESTORED: &str = "Unsaved";

/// `MessageBoxResult`'s flag for a checked do-not-ask check box; no StandardButton uses it.
pub const MESSAGE_BOX_CHECKED: u32 = 1 << 31;
/// What the engine asks Roblox at its start and waits for, and who starts it a little earlier
/// (first_answers.rs of renium-headless).
/// Two for each of two servers, in turn.
pub const FIRST_QUESTIONS: [&str; 4] = [
    "https://clientsettingscdn.roblox.com/v2/settings/application/PCStudioApp",
    "https://apis.roblox.com/guac-v2/v1/bundles/studio",
    "https://clientsettingscdn.roblox.com/v2/client-version/WindowsStudio64",
    "https://apis.roblox.com/oauth/.well-known/openid-configuration",
];
/// Of these four, test processes only need the public OpenID configuration.
pub const TEST_QUESTION: usize = 3;
const HEADER: usize = 4;
pub type InstanceId = u64;

/// In a test copy's private folder: the test must not start. Its removal says the same, but another
/// program can hold a file in it.
pub const REFUSED_COPY: &str = "refused";

/// Pass the test place between Studio, the driver and rbx. A reader can
/// open the file as soon as the name appears, even across volumes.
pub fn send_test_copy(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::{fs, io};
    match fs::rename(from, to) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            let part = to.with_extension(format!("{}.part", std::process::id()));
            let mut input = fs::File::open(from)?;
            let mut output = fs::File::create_new(&part)?;
            let copied = io::copy(&mut input, &mut output);
            drop(output);
            let sent = copied.and_then(|_| fs::rename(&part, to));
            let _ = fs::remove_file(if sent.is_ok() { from } else { &part });
            sent
        }
        result => result,
    }
}

/// Why a place does not open, by a line of Studio's log. The kind of failure comes first there.
pub fn place_failure(line: &str) -> Option<&str> {
    let (_, why) = line.split_once("[FLog::PlaceManager] Open Place failure : ")?;
    let kind = why.split_once(':');
    let kind = kind.filter(|(kind, _)| kind.chars().all(char::is_alphanumeric));
    Some(kind.map_or(why, |(_, why)| why).trim())
}

#[test]
fn a_place_that_does_not_open_has_a_reason() {
    let why = |said: &str| {
        let line = format!("1,6,Info [FLog::PlaceManager] Open Place failure : {said}\r");
        place_failure(&line).map(str::to_owned).unwrap()
    };
    assert_eq!(
        why("DataModelLoadingFailure:User is not authorized"),
        "User is not authorized"
    );
    assert_eq!(why("HTTP 404: gone"), "HTTP 404: gone");
    assert_eq!(
        place_failure("[FLog::PlaceManager] Start to open place"),
        None
    );
}

/// Equal for files with the same content, within one process.
pub fn digest(mut file: impl std::io::Read) -> std::io::Result<u64> {
    use std::hash::{DefaultHasher, Hasher};
    let (mut hash, mut part) = (DefaultHasher::new(), vec![0; 1 << 18]);
    loop {
        match file.read(&mut part)? {
            0 => return Ok(hash.finish()),
            n => hash.write(&part[..n]),
        }
    }
}

/// The folder of local plugins: the one Studio's settings name, else the usual one.
pub fn plugins_dir(local_app_data: &Path) -> PathBuf {
    let roblox = local_app_data.join("Roblox");
    named_plugins_dir(&roblox).unwrap_or_else(|| roblox.join("Plugins"))
}

/// The one that Studio's settings in `roblox` name.
pub fn named_plugins_dir(roblox: &Path) -> Option<PathBuf> {
    let settings = std::fs::read_dir(roblox)
        .ok()?
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.starts_with("GlobalSettings_") && name.ends_with(".xml")
        })
        .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())?;
    let text = std::fs::read_to_string(settings.path()).ok()?;
    let dir = text.split_once("\"PluginsDir\">")?.1.split_once('<')?.0;
    (!dir.is_empty()).then(|| PathBuf::from(dir.replace("&amp;", "&")))
}

/// A batch encoded from caller storage without allocating. Decoding yields one owned
/// vector whose strings and bytes still borrow the receive buffer. Unlike `Cow`, it is
/// covariant, so frames shorten their lifetime like plain references.
#[derive(Clone, Debug)]
pub enum Batch<'a, T> {
    Borrowed(&'a [T]),
    Owned(Vec<T>),
}

impl<T> Deref for Batch<'_, T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        match self {
            Batch::Borrowed(items) => items,
            Batch::Owned(items) => items,
        }
    }
}

impl<'a, T> From<&'a [T]> for Batch<'a, T> {
    fn from(items: &'a [T]) -> Self {
        Batch::Borrowed(items)
    }
}

impl<T> From<Vec<T>> for Batch<'_, T> {
    fn from(items: Vec<T>) -> Self {
        Batch::Owned(items)
    }
}

impl<T: PartialEq> PartialEq for Batch<'_, T> {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl<T: Serialize> Serialize for Batch<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        (**self).serialize(serializer)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Batch<'_, T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Vec::deserialize(deserializer).map(Batch::Owned)
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    pub version: u16,
    pub capabilities: u64,
    pub release_sha256: [u8; 32],
}

impl Hello {
    pub const EDIT: u64 = 1;
    pub const DXGI: u64 = 2;
    pub const PLAY: u64 = 4;
    pub const MULTI_CLIENT: u64 = 8;
    pub const PLUGINS: u64 = 16;
    pub const CLOUD: u64 = 32;
    pub const RIBBON: u64 = 64;
    pub const VIEWPORT: u64 = 128;

    pub fn negotiate(&self, peer: &Self, required: u64) -> Result<u64, Error> {
        if self.version != VERSION || peer.version != VERSION {
            return Err(Error::Version);
        }
        if self.release_sha256 != peer.release_sha256 {
            return Err(Error::Release);
        }
        let shared = self.capabilities & peer.capabilities;
        if shared & required != required {
            return Err(Error::Capability);
        }
        Ok(shared)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Instance<'a> {
    pub id: InstanceId,
    pub parent: InstanceId,
    pub index: u32,
    pub class: &'a str,
    pub name: &'a str,
    pub has_children: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Value<'a> {
    Nil,
    Bool(bool),
    Integer(i64),
    Number(f64),
    Text(&'a str),
    Vector3([f32; 3]),
    CFrame([f32; 12]),
    Ref(InstanceId),
    Bytes(&'a [u8]),
    Color3([f32; 3]),
    Enum { enum_type: &'a str, name: &'a str },
    UDim2([f32; 4]),
    Typed { kind: &'a str, text: &'a str },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Property<'a> {
    pub id: InstanceId,
    pub name: &'a str,
    #[serde(borrow)]
    pub value: Value<'a>,
}

/// Staged property changes share one ChangeHistoryService recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PropertyPhase {
    Stage,
    Commit,
    CommitComponent(usize),
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum PropertyPlayback {
    Play,
    Pause,
    Stop,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct PropertyDescriptor {
    pub name: String,
    pub owner: String,
    pub category: String,
    pub kind: String,
    pub asset_type: Option<String>,
    pub instance_type: Option<String>,
    pub readonly: bool,
    pub choices: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ContextSelection {
    pub services: bool,
    pub objects: bool,
    #[serde(default)]
    pub runtime_text: Option<InstanceId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExplorerMenuItem {
    pub action: String,
    pub text: String,
    pub shortcut: String,
    pub enabled: bool,
    pub checked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExplorerSearch {
    /// Continue the active ExplorerFilter at this service, or begin a new search.
    pub resume: Option<usize>,
    pub previous: usize,
    pub guest_ms: u64,
    pub budget: f64,
    pub cost_per_result: f64,
    pub cost_per_datum: f64,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub enum ExplorerProgress {
    More(usize),
    /// The localized result count.
    Done(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExplorerDefaults {
    pub place: u64,
    #[serde(default)]
    pub text_documents: bool,
    pub themed_checks: bool,
    pub increment: bool,
    pub show_plus: bool,
    pub select: bool,
    pub recommended: bool,
    pub expanded_view: bool,
    pub expand: bool,
    pub history: Vec<String>,
    pub bases: Vec<(String, String)>,
    /// Classes without a picture of their own, and whose GetClassIcon answers.
    #[serde(default)]
    pub icons: Vec<(String, String)>,
}

/// The Insert Object popup's QSettings key under `HKCU\Software\Roblox\RobloxStudio`.
pub const RECOMMENDED_ONLY: &str = "insertObjectsShowRecommendedOnlyMenu";
pub const INSERT_WINDOW_EXPANDED: &str = "insertObjectWindowExpandedView";

/// Viewport redraw bits in order. The last action clears only the statistics.
pub const OVERLAY_ACTIONS: [&str; 7] = [
    "MicroprofilerToggleAction",
    "testStatsAction",
    "testRenderStatsAction",
    "testNetworkStatsAction",
    "testPhysicsStatsAction",
    "testSummaryStatsAction",
    "testClearStatsAction",
];

/// Studio's actions that turn the selection. The engine answers once they are done.
pub const TURN_ACTIONS: [&str; 2] = ["rotateSelectionAction", "tiltSelectionAction"];

/// The actions on the tree of a test's server or client: their process has no plugin to run them,
/// only Studio's own of these names.
pub const NATIVE_ACTIONS: [(&str, &str); 29] = [
    ("Common/Cut", "cutAction"),
    ("Common/Copy", "copyAction"),
    ("Common/Paste", "pasteAction"),
    ("Common/PasteInto", "pasteIntoAction"),
    ("Common/Duplicate", "duplicateSelectionAction"),
    ("Common/Delete", "deleteSelectedAction"),
    ("Common/SelectAll", "selectAllAction"),
    ("Common/SelectParents", "selectParentsAction"),
    ("Common/SelectChildren", "selectChildrenAction"),
    ("BuilderTools/CopyPath", "copyPathAction"),
    ("BuilderTools/CopyUniqueId", "copyUniqueIdAction"),
    ("BuilderTools/CopyAsJson", "copyAsJsonAction"),
    (
        "BuilderTools/PasteAtOriginalLocation",
        "pasteAtOriginalLocationAction",
    ),
    (
        "BuilderTools/PasteIntoAtOriginalLocation",
        "pasteIntoAtOriginalLocationAction",
    ),
    ("BuilderTools/GroupAsModel", "groupSelectionAction"),
    ("BuilderTools/GroupAsFolder", "groupSelectionFolderAction"),
    ("BuilderTools/Ungroup", "ungroupSelectionAction"),
    ("BuilderTools/Anchor", "anchorAction"),
    ("BuilderTools/Lock", "lockAction"),
    ("BuilderTools/UnlockAll", "unlockAllAction"),
    ("BuilderTools/ZoomExtents", "zoomExtentsAction"),
    ("BuilderTools/ClearSelection", "clearSelectionAction"),
    ("BuilderTools/RotateSelection", "rotateSelectionAction"),
    ("BuilderTools/TiltSelection", "tiltSelectionAction"),
    ("Constraints/ShowDetails", "showConstraintDetailsAction"),
    ("Constraints/ShowWelds", "showWeldsAction"),
    ("GridMaterial/Toggle", "toggleGridMaterialAction"),
    ("UIVisibility/Toggle", "toggleUIVisibilityAction"),
    (
        "WireframeRendering/Toggle",
        "toggleWireframeRenderingAction",
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum FileSyncStatus {
    NotSynced,
    SyncedAsRoot,
    SyncedAsDescendant,
    Errored,
    AncestorErrored,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ExplorerClassIcon {
    ClientScript,
    AutoUpdate,
    Accessory(String),
    Avatar,
    Makeup,
    TintedFolder(f64),
    Custom { uri: String, tint: Option<[f32; 3]> },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum ReimportStatus {
    Progress(f32),
    Watched,
    Idle,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ExplorerDecoration {
    Ghost {
        id: InstanceId,
        parent: InstanceId,
        class: String,
        name: String,
    },
    RemoveGhost(InstanceId),
    StreamPin {
        id: InstanceId,
        depth: i32,
        pinned: bool,
    },
    Negated {
        id: InstanceId,
        enabled: Option<bool>,
    },
    Reimport {
        id: InstanceId,
        status: Option<ReimportStatus>,
    },
    PackageOverride {
        id: InstanceId,
        change: Option<String>,
    },
    Package {
        parent: InstanceId,
        modified: Option<u32>,
        update: bool,
        auto: bool,
        overrides: bool,
    },
    Collaborator {
        id: InstanceId,
        colors: Vec<u32>,
    },
    /// getIsIconEnabled turned off (or back on) for this instance's row.
    Disabled {
        id: InstanceId,
        disabled: bool,
    },
    AuroraDisabled(bool),
    GuiShown(bool),
    ChatMigration {
        running_tcs: bool,
        auto_migrated: bool,
    },
    LiveSync {
        id: InstanceId,
        synced: bool,
        message: Option<String>,
    },
    FileSync {
        id: InstanceId,
        status: FileSyncStatus,
        tooltip: Option<String>,
        ancestor_icon: bool,
        #[serde(default)]
        collaborators: Vec<(FileSyncStatus, String)>,
    },
    AvatarIcons(bool),
    ClassIcon {
        id: InstanceId,
        source: Option<ExplorerClassIcon>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RibbonSetting {
    pub key: String,
    pub selected: String,
    pub options: Vec<String>,
    #[serde(default)]
    pub range: Option<[f32; 4]>,
}

/// The legacy Team Create callout has three localized labels, the last optional.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConnectionCallout {
    pub width: i32,
    pub alert: bool,
    pub title: String,
    pub message: String,
    pub tip: String,
}

/// An action's live state, as Ribbon's ControlSignalStore binds it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RibbonState {
    pub uri: String,
    pub enabled: bool,
    #[serde(default)]
    pub checkable: bool,
    #[serde(default)]
    pub checked: bool,
    /// An absent plugin registration is different from a registered, hidden action.
    #[serde(default)]
    pub nonexistent: bool,
    /// Exists and Visible.
    pub visible: bool,
    /// Exists and VisibleOnRibbon, else Visible.
    pub ribbon: bool,
    /// Changed signals carry Text, Tooltip, the first shortcut and Icon. ListAsync provides the
    /// initial values.
    #[serde(default)]
    pub presentation: Option<Box<[String; 4]>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RibbonAction {
    pub uri: String,
    pub model: String,
    pub text: String,
    pub tooltip: String,
    pub icon: String,
    pub shortcut: String,
    pub plugin: Option<Box<RibbonPlugin>>,
}

/// Add Tools uses the owner's tool URI independently of toolbar placement.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RibbonPlugin {
    pub source: PluginSource,
    pub id: String,
    /// ItemId and DataModel from Tools:ListAsync.
    pub tool: Option<[String; 2]>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Edit<'a> {
    Set(#[serde(borrow)] Property<'a>),
    Create {
        parent: InstanceId,
        class: &'a str,
        name: &'a str,
    },
    Move {
        id: InstanceId,
        parent: InstanceId,
        index: u32,
    },
    Delete(InstanceId),
    Attribute(#[serde(borrow)] Property<'a>),
    Tag {
        id: InstanceId,
        name: &'a str,
        present: bool,
    },
    CreateIncremented {
        parent: InstanceId,
        class: &'a str,
    },
    Path2D {
        id: InstanceId,
        /// Position, left tangent and right tangent as scale/offset pairs.
        points: Vec<[[f32; 4]; 3]>,
        closed: bool,
    },
    InsertObject {
        parent: InstanceId,
        class: &'a str,
        increment: bool,
        select: bool,
    },
    PivotTo {
        id: InstanceId,
        cframe: [f32; 12],
        scale: Option<f32>,
    },
    /// `Instance:ResetPropertyToDefault`.
    Reset {
        id: InstanceId,
        name: &'a str,
    },
    AnimationGraph {
        graph: InstanceId,
        changes: Vec<GraphChange>,
    },
    RigLabel {
        descriptor: InstanceId,
        label: String,
        value: RigValue,
    },
    ClearModelPivot(InstanceId),
    /// Find or create a StringValue or NumberValue under the given parent.
    NamedValue(#[serde(borrow)] Property<'a>),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum RigValue {
    Joint(Option<InstanceId>),
    Size(f32),
    ResetTpose,
    /// Open or create the DigitsRigDescription corresponding to a wrist label.
    EnsureHand,
    AutoMapHand,
    AutoMapBody,
    EnforceTpose,
    AutoInitialize,
    AutoSize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RigQuery {
    pub previous: Option<InstanceId>,
    pub body: Vec<String>,
    pub hand: Vec<String>,
}

/// One graph gesture shares a ChangeHistoryService recording.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum GraphChange {
    Position {
        node: InstanceId,
        point: [f32; 2],
    },
    Wire {
        node: InstanceId,
        pin: String,
        source: Option<InstanceId>,
    },
    Insert {
        kind: String,
        point: [f32; 2],
    },
    AppendInput {
        node: InstanceId,
        source: InstanceId,
    },
    DeleteInput {
        node: InstanceId,
        pin: String,
    },
    RenameInput {
        node: InstanceId,
        wire: InstanceId,
        name: String,
    },
    ReorderInputs {
        node: InstanceId,
        pins: Vec<String>,
    },
    BindParameter {
        node: InstanceId,
        key: String,
        source: Option<InstanceId>,
        hint: Option<InstanceId>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SelectionMember {
    pub id: InstanceId,
    pub cframe: [f32; 12],
    pub size: [f32; 3],
    pub pivot: [f32; 12],
    pub model_scale: Option<f32>,
    pub uniform_scale: bool,
    /// Smallest and largest part dimensions, independent of model extents.
    pub part_span: [f32; 2],
    pub single_truss: bool,
    pub primary: Option<(InstanceId, [f32; 12])>,
    pub pivot_editable: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ViewportInfo {
    pub audio: AudioBillboards,
    /// Terrain can change a ground path independently of camera motion.
    pub rolloff_revision: Option<u32>,
    /// Only newly tracked or renamed sounds and emitters, independent of Explorer expansion.
    pub audio_names: Vec<(InstanceId, String)>,
}

/// One projection per emission source, shared by every sound on it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AudioBillboards {
    pub viewport: [f32; 2],
    pub pointer: AudioPointer,
    pub colors: [[f32; 3]; 2],
    pub members: Vec<AudioMember>,
    pub icons: Vec<AudioIcon>,
}

/// DragSelecting and Transform's Rubberband snapshot on the first move.
/// Rubberband uses the camera back vector to reject points behind it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum SelectionDrag {
    Begin {
        alt: bool,
        transform: bool,
    },
    Update {
        origin: [f32; 3],
        planes: [[f32; 4]; 4],
        back: [f32; 3],
        extend: bool,
    },
    End,
}

/// Keep the original wheel delta intact until the focused GUI hit test
/// decides whether the game or the billboard owns this event.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioWheel {
    pub source: InstanceId,
    pub at: [f32; 2],
    pub cursor: [f32; 2],
    pub steps: f32,
    pub delta: [f32; 2],
    pub mods: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioPointer {
    #[default]
    Cursor,
    Center,
    Captured,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioMember {
    pub item: InstanceId,
    pub icon: Option<u32>,
    pub selected: bool,
    pub variant: AudioVariant,
}

/// In pixels of the focused DataModel's camera, including in Play.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioIcon {
    pub source: InstanceId,
    pub center: [f32; 3],
    pub far: bool,
    pub occluded: bool,
}

/// MeteringUtil.variantRank, in order of precedence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AudioVariant {
    Alert,
    Warning,
    Success,
    Standard,
}

/// `details` of the question whether to stop a plugin, in `headless`. Until the answer the plugin keeps the
/// engine's main thread.
pub const RUNS_ON: &str = "It runs on until then";

pub const MAX_TEST_CLIENTS: usize = 100;
/// StudioTestService takes up to eight players per call, including AddPlayers.
pub const PLAYERS_PER_CALL: u8 = 8;

/// Consecutive AddPlayers calls share Studio's pending count. Give them
/// equal groups and start any remainder with the server.
pub fn initial_players(clients: u8) -> u8 {
    clients - clients.saturating_sub(1) / PLAYERS_PER_CALL * PLAYERS_PER_CALL
}

/// Match a plugin's first group once. Allow the usual three minutes to
/// start, as a Mac reports the count only when the server is ready.
pub struct PreparedServer {
    clients: u8,
    until: std::time::Instant,
}

impl PreparedServer {
    pub fn new(clients: u8) -> Self {
        Self {
            clients,
            until: std::time::Instant::now() + std::time::Duration::from_secs(180),
        }
    }

    pub fn count(prepared: Option<Self>, first: u8) -> u8 {
        prepared
            .filter(|s| initial_players(s.clients) == first && std::time::Instant::now() < s.until)
            .map_or(first, |s| s.clients)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlayMode {
    Run,
    Solo,
    Server { clients: u8 },
    Here,
}

/// `frames` frames at least `interval_ms` apart, the first once the engine reports everything on
/// view loaded or `timeout_ms` has passed. One frame goes to `path`, a PNG; several to
/// `<path's name>-<number>.png`; without a path they are only drawn. The renderer stays for `linger_ms` after the last. With no
/// `frames` it ends the capture that runs, with one more frame.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capture<'a> {
    pub path: &'a str,
    pub width: u32,
    pub height: u32,
    pub frames: u32,
    pub interval_ms: u32,
    pub timeout_ms: u32,
    /// With the default timeout, let Studio finish building the view while it makes progress.
    pub wait_for_progress: bool,
    pub linger_ms: u32,
    /// Beside the frames, what is played meanwhile, in `path` with the ending `wav`.
    pub sound: bool,
    /// The id of a plugin's panel, headless, or empty for the viewport.
    pub panel: &'a str,
}

impl Capture<'_> {
    /// How long headless Studio can spend building the view before it takes the first frame.
    pub fn loading_ms(&self) -> u32 {
        if self.wait_for_progress {
            180_000
        } else {
            self.timeout_ms
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Captured {
    pub width: u32,
    pub height: u32,
    /// Without a path, all that were drawn from the first to the last.
    pub frames: u32,
    /// Everything on view was loaded at the first.
    pub settled: bool,
    /// From the request to the last frame.
    pub ms: u32,
    pub sound: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlayState {
    Stopped,
    Starting,
    Running(PlayMode),
    Stopping,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountInfo<'a> {
    pub user_id: u64,
    pub username: &'a str,
    pub display_name: &'a str,
    pub avatar_url: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoginAction {
    /// Answered with `LoginUrl`, for Roblox's login page inside the shell's window.
    Page,
    /// The same page in the user's browser, which starts Studio with the answer.
    Browser,
    SignUp,
    /// Do not wait for the next try with the saved sign-in.
    Again,
    /// Ask for a login instead of trying again.
    Choose,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoginWait {
    Paused,
    Trying,
    Over,
    /// Another Renium window is signing in, and this one's turn comes after it.
    Turn,
    /// A proxy answers this number and lets nothing through, or [`UNTRUSTED`]. Only without a window.
    Refused(u32),
}

/// curl's number where Studio doesn't trust the certificate of a server.
pub const UNTRUSTED: u32 = 60;

/// Text that must not reach a trace or log.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Secret<'a>(pub &'a str);

impl std::fmt::Debug for Secret<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum InboxCommand {
    Watch(u64),
    Update {
        user: u64,
        newest: String,
        seen: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum InboxEvent {
    New,
    Read(String),
    ReadAll,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationItem<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    pub timestamp_ms: u64,
    pub read: bool,
    pub category: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolboxTab {
    Marketplace,
    Inventory,
    Creations,
    Recent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AssetKind {
    Model,
    Audio,
    Mesh,
    Decal,
    Plugin,
    Font,
    Video,
    Animation,
    Package,
    /// Catalog entries use the hosted engine's Enum.AssetType value.
    Avatar(u32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolboxSort {
    #[default]
    Relevance,
    MostTaken,
    Favorites,
    Updated,
    Ratings,
    Name,
    DateModified,
    DateCreated,
    Creator,
}

/// Inventory uses separate user and group id namespaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolboxCreator {
    User(u64),
    Group(u64),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolboxInventory {
    pub creators: Vec<ToolboxCreator>,
    pub creator_target_id: Option<u64>,
    pub order: ToolboxSort,
    pub unverified: bool,
    pub exclude_groups: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetItem<'a> {
    pub asset_id: u64,
    pub name: &'a str,
    pub creator: &'a str,
    pub creator_id: Option<ToolboxCreator>,
    pub creator_verified: bool,
    pub description: Option<&'a str>,
    pub genres: Option<&'a str>,
    pub kind: AssetKind,
    pub price_robux: Option<u32>,
    pub vote_up: u32,
    pub vote_down: u32,
    pub thumbnail_url: &'a str,
    pub updated: &'a str,
    pub created: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompletionKind {
    Keyword,
    Variable,
    Function,
    Method,
    Property,
    Event,
    Class,
    Enum,
    Service,
    Snippet,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletionItem {
    pub label: String,
    pub detail: String,
    pub insert_text: String,
    pub kind: CompletionKind,
    /// The 0-based column the text replaces from, where that is not the start of the word.
    #[serde(default)]
    pub from: Option<u32>,
    /// Documentation, its page and its code sample; empty when it has none.
    #[serde(default)]
    pub doc: String,
    #[serde(default)]
    pub link: String,
    #[serde(default)]
    pub sample: String,
    /// How many more forms the function has.
    #[serde(default)]
    pub overloads: u32,
    /// A method after `.`, or something else after `:`.
    #[serde(default)]
    pub wrong: bool,
    #[serde(default)]
    pub deprecated: bool,
}

/// What the editor asks Studio's language server about a position.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScriptAsk {
    Complete,
    Hover,
    Signature,
    Declaration,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptHover {
    pub title: String,
    pub detail: String,
    pub doc: String,
    pub link: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptSignatures {
    pub active: u32,
    pub signatures: Vec<ScriptSignature>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptSignature {
    pub label: String,
    pub doc: String,
    /// Which of the parameters the caret is at.
    pub parameter: u32,
    pub parameters: Vec<ScriptParameter>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptParameter {
    /// The part of the signature's label that names it.
    pub label: [u32; 2],
    pub doc: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Info,
    Hint,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic<'a> {
    pub line: u32,
    pub col: u32,
    pub end_line: u32,
    pub end_col: u32,
    pub severity: DiagnosticSeverity,
    pub message: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OutputLevel {
    Print,
    Info,
    Warning,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DebugAction {
    Pause,
    Resume,
    StepOver,
    StepInto,
    StepOut,
    Never,
    Always,
    Unhandled,
    RunToCursor {
        id: InstanceId,
        line: u32,
    },
    /// The Call Stack's selected frame (1 is the innermost), where Watch evaluates.
    SelectFrame(u32),
    /// Expand this debugger thread and select its innermost frame.
    SelectThread(u64),
    SetBreakpointFlag {
        id: InstanceId,
        line: u32,
        flag: BreakpointFlag,
        value: bool,
    },
    SetAllBreakpoints(bool),
    DeleteAllBreakpoints,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BreakpointFlag {
    Enabled,
    ContinueExecution,
    RemoveOnHit,
}

/// The fields shared by BreakpointEditDialog and the direct insert actions.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BreakpointSettings {
    pub enabled: bool,
    pub condition: String,
    pub log_message: String,
    pub continue_execution: bool,
    pub remove_on_hit: bool,
    /// Edit, PlayClient, PlayServer in GameStateType order. None means All Contexts.
    pub contexts: Option<[bool; 3]>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum BreakpointEdit {
    Insert(BreakpointSettings),
    Configure(BreakpointSettings),
    Delete,
    Condition(String),
    LogMessage(String),
    OpenChild {
        guid: String,
        context: u8,
    },
    Child {
        guid: String,
        context: u8,
        enabled: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BreakpointChild {
    pub guid: String,
    pub context: Option<u8>,
    pub enabled: bool,
    pub valid: bool,
    pub name: String,
    pub script: Option<InstanceId>,
}

/// A disabled MetaBreakpoint still exists. BreakpointChanged tracks its presence.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BreakpointDetails {
    pub contexts: Option<[bool; 3]>,
    pub name: String,
    pub source: Option<String>,
    pub id: InstanceId,
    pub line: u32,
    pub guid: String,
    pub enabled: bool,
    pub valid: bool,
    pub logpoint: bool,
    pub children: Vec<BreakpointChild>,
    pub condition: String,
    pub log_message: String,
    pub continue_execution: bool,
    pub remove_on_hit: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScriptWindow {
    Analysis,
    Breakpoints,
    CallStack,
    Watch,
    ObjectBrowser,
    TaskScheduler,
    Evaluate,
    SceneMonitor,
    Diagnostics,
    ScriptPerformance,
}

impl ScriptWindow {
    pub fn performance_table(self) -> bool {
        matches!(
            self,
            Self::Diagnostics | Self::ScriptPerformance | Self::TaskScheduler
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScriptRow {
    pub id: InstanceId,
    pub line: u32,
    pub cells: Vec<String>,
}

impl ScriptRow {
    /// Performance items pack an opaque key above the low four bits
    /// (leaf/closed/open, selection and current item).
    pub const PERF_SELECTED: u64 = 4;
    pub const PERF_CURRENT: u64 = 8;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackFrame<'a> {
    pub script_id: Option<InstanceId>,
    pub name: &'a str,
    pub line: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlayRole {
    Server,
    Client,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PluginSource {
    Local,
    Cloud,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginInfo<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub source: PluginSource,
    pub asset_id: u64,
    pub version: u64,
    pub enabled: bool,
    pub loaded: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginCommand<'a> {
    pub uri: &'a str,
    pub plugin_id: &'a str,
    pub model: &'a str,
    pub ribbon: bool,
    pub text: &'a str,
    pub tooltip: &'a str,
    pub icon: &'a str,
    pub shortcut: &'a str,
    pub enabled: bool,
    pub checkable: bool,
    pub checked: bool,
}

/// One ToolState can place several actions, and an action can occur in multiple tools.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginTool {
    pub plugin_id: String,
    pub id: String,
    pub label: String,
    /// PreferredToolbarUri.ItemId for the standalone Ribbon, empty for other owners.
    pub toolbar: String,
    pub controls: Vec<String>,
    /// Full StudioUri references when duplicating Plugins, visible command keys on custom tabs.
    pub custom_controls: Option<Box<[String]>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WidgetKind {
    Dock,
    QWidget,
    Floating([u32; 2]),
    Right,
    Top,
    Bottom,
    /// Studio has not shown it yet, so it has no place.
    Unopened,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginWidget<'a> {
    pub id: &'a str,
    pub plugin_id: &'a str,
    pub title: &'a str,
    pub kind: WidgetKind,
    pub open: bool,
    pub min_size: [u32; 2],
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginMenuItem<'a> {
    pub text: &'a str,
    pub shortcut: &'a str,
    pub enabled: bool,
    pub checked: Option<bool>,
    pub separator: bool,
    pub submenu: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputTarget<'a> {
    Viewport,
    Widget(&'a str),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum PluginInputEvent<'a> {
    Pointer {
        x: f32,
        y: f32,
        buttons: u8,
        mods: u8,
    },
    Button {
        x: f32,
        y: f32,
        button: u8,
        down: bool,
        mods: u8,
    },
    Wheel {
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
        mods: u8,
    },
    Key {
        vk: u16,
        scan: u16,
        down: bool,
        repeat: bool,
        /// Shift, Control, Alt, Windows key, keypad.
        mods: u8,
        text: &'a str,
    },
    Text(&'a str),
    Focus(bool),
    Leave,
    /// What an input method is composing and has not entered yet.
    Compose(&'a str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HttpMethod {
    Get,
    Post,
    Patch,
    Put,
    Delete,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalSecret {
    pub original: Option<String>,
    pub name: String,
    pub domain: String,
    /// Only a new value provided by the author. Existing values never leave Studio.
    pub replacement: Option<String>,
}

impl std::fmt::Debug for LocalSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LocalSecret(..)")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlaceSecurity {
    Read,
    SetHttpEnabled(bool),
    SetInsertFreeAssetsAllowed(bool),
    /// GameSettings uses the same place-bound request for a snapshot or a diff.
    StudioCollaboration {
        drafts: Option<bool>,
        team: Option<bool>,
    },
    StudioSecretsRead,
    StudioSecretsWrite {
        rows: Vec<LocalSecret>,
        removed: Vec<String>,
    },
    StudioUniverseName {
        universe: u64,
        name: String,
    },
    StudioVoiceVisible,
    StudioSecretMatches(Box<LocalSecret>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishAs {
    pub universe: u64,
    pub name: String,
    pub publish: bool,
    pub target: PublishTarget,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PublishTarget {
    New {
        creator: u64,
        team_create: bool,
    },
    Existing {
        place: u64,
        name: String,
        retry: Option<bool>,
    },
    Retry {
        place: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PublishFailure {
    None,
    Other,
    TeamCreateConflict,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TeamCommand {
    Watch(u64),
    Inspect,
    Highlights(bool),
    Jump(u64),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ManageCollaborators {
    Friends(u64),
    Exact(String),
    Check(Vec<u64>),
    CancelCheck,
    Save,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TeamStatus {
    Editors {
        local: u64,
        highlights: bool,
        documents: Vec<(u64, String)>,
    },
    Highlights(bool),
    Jumped(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CollaboratorStatus {
    None,
    Editing3D,
    Scripting,
    PrivateScripting,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Collaborator<'a> {
    pub user_id: u64,
    pub username: &'a str,
    pub color: [u8; 3],
    pub status: CollaboratorStatus,
    pub idle: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DraftStatus {
    Ok,
    Outdated,
    ScriptRemoved,
    Committed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub id: InstanceId,
    pub status: DraftStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DraftAction {
    Commit,
    Discard,
    Update,
    Restore,
    ShowDiff,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Surface {
    pub generation: u64,
    /// NT handle already duplicated into the receiver, once per generation.
    pub receiver_handle: Option<u64>,
    pub adapter_luid: u64,
    pub width: u32,
    pub height: u32,
    pub dxgi_format: u32,
    pub acquire_key: u64,
    pub release_key: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DraggerSettings {
    pub axes: [[f32; 3]; 4],
    /// The local axes' "L": DraggerPassiveColor, or Select Color for the classic draggers.
    pub mark: [f32; 3],
    pub next_gen: bool,
    pub scale: f32,
    pub negative_axes: bool,
    pub planes: bool,
    pub trackball: bool,
    /// "Use Bounding Box Move Handles".
    pub bounding_box: bool,
    pub show_while_dragging: bool,
    pub show_measurement: bool,
    /// FFlag DraggerHandlePickability: MovePlanarHandleView's square side, 0.8 for 0.7 studs.
    pub pickable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum CursorLock {
    Never,
    FpsOnly,
    BothModes,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Navigation {
    pub cursor_lock: CursorLock,
    pub new_controls: bool,
    pub industry: bool,
    pub locked: bool,
    pub alt_rotate: bool,
    pub orbit_speed: f32,
    /// Camera.Focus.Position can be off-axis. Industry navigation uses a
    /// separate StudioCameraService.GraspDistance for its orbit radius.
    pub focus_position: [f32; 3],
    pub focus_distance: f32,
    pub mouse_multiplier: f32,
    pub shift_factor: f32,
    pub rotate_shift_factor: f32,
    pub focus_fill_percent: f32,
    pub zoom_step: f32,
    pub logarithmic_zoom: bool,
    pub ortho_height: Option<f32>,
}

impl Default for Navigation {
    fn default() -> Self {
        Self {
            cursor_lock: CursorLock::FpsOnly,
            new_controls: false,
            industry: false,
            locked: false,
            alt_rotate: false,
            orbit_speed: 0.,
            focus_position: [0.; 3],
            focus_distance: 0.,
            mouse_multiplier: 1.,
            shift_factor: 1.,
            rotate_shift_factor: 1.,
            focus_fill_percent: 100.,
            zoom_step: 0.,
            logarithmic_zoom: false,
            ortho_height: None,
        }
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct CameraState {
    pub navigation: Navigation,
    pub transform: [f32; 12],
    pub vertical_fov: f32,
    pub speed: f32,
    pub shift_speed: f32,
    pub pan_speed: f32,
    pub wheel_speed: f32,
    pub zoom_to_mouse: bool,
    pub dragger: DraggerSettings,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AudioReference {
    pub id: InstanceId,
    pub class: String,
    pub name: String,
    pub path: String,
    pub length: Option<f64>,
    #[serde(default)]
    pub assets: Vec<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioCurve {
    pub directional: bool,
    pub id: InstanceId,
    pub name: String,
    pub class: String,
    pub count: usize,
    pub points: Vec<[f32; 2]>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlayerSettings {
    pub asset: String,
    pub volume: f64,
    pub speed: f64,
    pub looping: bool,
    pub playback: [f64; 2],
    pub loop_region: [f64; 2],
    pub position: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlayerData {
    pub id: InstanceId,
    pub name: String,
    pub class: String,
    pub count: usize,
    pub can_route: bool,
    pub settings: PlayerSettings,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum PlayerAction {
    Save(PlayerSettings),
    Preview(PlayerSettings),
    Play(f64),
    Seek(f64),
    Context(bool),
    Stop,
    Close,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum PlayerUpdate {
    Open(PlayerData),
    Changed(PlayerSettings),
    Waveform { length: f64, samples: Vec<f32> },
    AssetName(String),
    Position(f64),
    Playing(bool),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DynamicsData {
    pub id: InstanceId,
    pub name: String,
    pub class: String,
    pub count: usize,
    pub bypass: bool,
    /// Threshold (MaxLevel for limiters), ratio, attack, release, makeup gain.
    pub values: [f32; 5],
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EqualizerData {
    pub id: InstanceId,
    pub name: String,
    pub class: String,
    pub count: usize,
    pub bypass: bool,
    pub filter: String,
    pub resolution: usize,
    /// Two crossovers interleaved with L/M/H gains, or frequency, gain and Q for a filter.
    pub values: [f32; 5],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum EqualizerAction {
    Set {
        dragging: bool,
        values: [f32; 5],
        filter: String,
        bypass: bool,
    },
    Response {
        values: [f32; 5],
        filter: String,
        hz: Vec<f32>,
    },
    Analyze(bool),
    Close,
}

/// Live engine readings. Each edge carries the destination id and spatial gain.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioNode {
    pub id: InstanceId,
    pub class: String,
    pub name: String,
    pub path: String,
    pub asset: Option<String>,
    pub state: Option<String>,
    pub volume: Option<f32>,
    pub level: Option<f32>,
    pub distance: Option<f32>,
    pub attenuation: Option<f32>,
    pub db: Vec<Vec<f32>>,
    pub groups: Vec<f32>,
    pub detached: Option<String>,
    pub gain: Option<f32>,
    pub outputs: Vec<(InstanceId, f32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EditorSource {
    Tags,
    Styles,
    /// The default tag folder holds Folder tags that TagManager converts at load.
    LegacyTags,
    /// Which scripts the last QueryScriptIndex answered with, where they are and their names.
    Scripts,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SliceSource {
    pub size: [u32; 2],
    pub tint: [f32; 3],
    /// SliceEditor edge order is left, right, top, bottom.
    pub rect: [f32; 4],
    /// Full-texture reads only. Offset followed by signed ImageRectSize.
    #[serde(default)]
    pub crop: Option<[f32; 4]>,
}

/// Engine layout in camera pixels. Relative values are styled UDim2s in wire order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuiObject {
    pub id: InstanceId,
    pub parent: InstanceId,
    pub rect: [f32; 4],
    pub parent_rect: [f32; 4],
    pub angle: f32,
    pub anchor: [f32; 2],
    pub span: [f32; 2],
    pub position: [f32; 4],
    pub size: [f32; 4],
    pub visible: bool,
    /// CanvasPosition minus leading padding, then the position scale span.
    /// Absent for an unpadded, non-scrolling parent.
    #[serde(default)]
    pub content: Option<[f32; 4]>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SceneQuery {
    UnparentedInstances,
    ScriptMemory,
    TriangleComposition,
    RenderAttribution,
    #[default]
    InstanceComposition,
    AudioMemory,
    AnimationMemory,
    CollisionGeometryMemory,
}

/// Request-zero Collections events carry this signal or an empty invalidation.
pub const GUEST_SELECTION_CLEARED: &str = "guestSelectionCleared";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum CollectionAction {
    /// Take a new sample on the guest's one-second heartbeat.
    Sample,
    /// Republish the current state without a new sample, as the guest does
    /// after a selection change.
    Publish,
    Toggle {
        id: u64,
        callback: String,
        enabled: bool,
    },
    Highlight(u64),
    Script {
        path: String,
        line: u32,
    },
    /// Drop the guest's cached handles and selection tracking when the dock closes.
    Release,
    ClearHighlights,
    /// Full path resolved by the guest, to open in the editable document.
    OpenScript {
        path: String,
        line: u32,
    },
}

/// What a viewport click takes from the ray (DraggerSchemaCore/getMouseTarget and
/// DraggerFramework's SelectionCycleCache).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum PickMode {
    /// The first part hit, locked or not, as the Lock and Anchor tools take it.
    Hit,
    /// What the first hit selects: nothing for a locked part, else its topmost Model or Tool.
    Select,
    /// Alt: the unlocked parts along the ray in turn, moving on when `advance` is set.
    Cycle {
        advance: bool,
    },
    /// Select's target with the sub-part scope flipped (shouldSelectSubPart).
    SubPart,
    /// HoverTracker.update: Select's target, or with Alt the cycle's next without moving on,
    /// becomes StudioService.HoverInstance and gets Studio's hover box; `None` clears it.
    Hover(Option<bool>),
    /// ExtrudeHandles' enlarged target loses to a raw hit on a selected part.
    ScaleHandle {
        alt: bool,
        hover: bool,
    },
    /// ColorFillTool paints the hit part within the current drag recording.
    Paint(u32),
    Constraint(ConstraintInput),
    Transform {
        alt: bool,
        shift: bool,
    },
    Workplane,
    /// getFaceInstance: the Decal or Texture on the side hit.
    Face,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum ConstraintInput {
    Hover,
    Leave,
    Press,
    Close,
}

/// A gizmo press changes selection and free-drag eligibility even when
/// the Explorer has not loaded the clicked instance's class yet.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum PickGizmo {
    Attachment,
    Constraint,
    ScaleHandle,
    Align([f32; 12]),
    Workplane {
        frame: [f32; 12],
        size: [f32; 3],
        origin: [f32; 3],
        direction: [f32; 3],
    },
}

/// SelectionCycleCache's first successful ray, in engine viewport pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SelectionCycle {
    pub eye: [f32; 3],
    pub cursor: [f32; 2],
    pub viewport: [f32; 2],
}

/// A tutorial TextButton gets first refusal before the viewport pick.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum TutorialPick {
    Press(PickMode),
    Release,
    Click { up: [f32; 2], mode: PickMode },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum DragOp {
    Begin {
        physical: bool,
        collisions: bool,
        bounds: Option<([f32; 12], [f32; 3])>,
    },
    Move([f32; 3]),
    Transform([f32; 12]),
    Scale {
        anchor: [f32; 3],
        basis: [[f32; 3]; 3],
        scale: [f32; 3],
        uniform: bool,
    },
    /// The Select dragger's free drag (DraggerSchemaCore/FreeformDragger): the cursor `at` and the
    /// press that began it, in a viewport of `size`. Shift stops snapping, Alt alignment.
    Freeform {
        press: [f32; 2],
        at: [f32; 2],
        size: [f32; 2],
        shift: bool,
        alt: bool,
        /// R rotates about the face normal, T tilts toward camera right.
        tilt: Option<bool>,
    },
    End {
        commit: bool,
        stop_collisions: bool,
        snap_reach: f32,
        join: bool,
    },
    Workplane {
        frame: [f32; 12],
        delta: [f32; 3],
        grid: f32,
        align: Option<[f32; 12]>,
    },
}

impl DragOp {
    /// Begin, keyboard turns and release are ordered even in a burst of pointer events.
    pub fn coalescible(&self) -> bool {
        !matches!(
            self,
            Self::Begin { .. } | Self::Freeform { tilt: Some(_), .. } | Self::End { .. }
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum AccessoryExport {
    CheckAccess,
    Start,
    Confirmed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum DynamicHeadRequest {
    CheckAccess,
    Mood(String),
    Head {
        rig: InstanceId,
        maps: [String; 4],
    },
    Ownership,
    Export,
    AccessoryTypes(InstanceId),
    Accessory {
        rig: InstanceId,
        maps: [String; 4],
        kind: String,
    },
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub enum DynamicHeadUpdate {
    Allowed(bool),
    AccessoryTypes(Result<(Vec<String>, String), String>),
    Ownership(String),
    Error(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum CageImport {
    Bundle,
    Head,
    Accessory,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum CageMeshAction {
    CheckAccess,
    Export,
    Clean,
    FixStiffness,
    Test,
    Import {
        kind: CageImport,
        id: f64,
        rig: InstanceId,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum AccessoryCage {
    Outer,
    Inner,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum AccessorySkin {
    Disabled,
    Override,
    Preserve,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum AccessoryFit {
    AddPreview(u64),
    Begin {
        part: u64,
        attachment: String,
        scale: String,
        bounds: [f32; 3],
        offset: [f32; 3],
    },
    Release,
    BringToView,
    Cage {
        side: Option<AccessoryCage>,
        opacity: f32,
        reset: bool,
    },
    CageOpacity(f32),
    MoveCage(Vec<(u32, [f32; 3])>),
    Focus,
    Opacity(f32),
    OverrideSkin(bool),
    PickPreview(bool),
    Generate {
        legacy: bool,
    },
    PreviewAvatar(u64),
    PreviewCage(Vec<(u32, [f32; 3])>),
    PreviewLayers(Vec<u64>),
    PreviewThumbnail {
        id: u64,
        wheel: bool,
    },
    PreviewFrame {
        size: [u16; 2],
        camera: Option<[f32; 12]>,
        animation: u64,
        playhead: f32,
    },
    SearchCatalog(String),
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct AccessoryPoints {
    pub side: AccessoryCage,
    pub frame: [f32; 12],
    pub scaled: bool,
    pub vertices: Vec<[f32; 3]>,
    pub edges: Vec<[u32; 2]>,
}

/// PreviewConstants layout order: avatar bundles, clothing and animations.
pub type AccessoryCatalog = [Vec<(u64, String)>; 3];

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub enum AccessoryFitUpdate {
    Camera,
    Catalog(Box<AccessoryCatalog>),
    Custom(Box<AccessoryCatalog>),
    Matches(String, Vec<u64>),
    Picked(Option<(u64, String, bool)>),
    PreviewImage([u32; 2], Vec<u8>, f32, f32, bool),
    Thumbnail([u32; 2], Vec<u8>),
    Points(Box<AccessoryPoints>),
    ResetCage(AccessoryCage, Vec<[f32; 3]>),
    CageFrame([f32; 12]),
    Controls {
        opacity: f32,
        skin: Option<AccessorySkin>,
    },
    Bounds(bool),
    Generated(String),
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum AvatarRig {
    Rthro,
    RthroSlender,
    R15,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum ImportedAvatarTool {
    Configure,
    Export,
    Test,
}

/// Sorted R6 body part and R15 limb keys for the FBX configuration grid.
pub const AVATAR_LIMBS: [(&str, &str); 6] = [
    ("Head", "Head"),
    ("LeftArm", "Left Arm"),
    ("LeftLeg", "Left Leg"),
    ("RightArm", "Right Arm"),
    ("RightLeg", "Right Leg"),
    ("Torso", "Torso"),
];

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct AvatarConfiguration {
    pub base: String,
    pub clear_on_focus: bool,
    pub meshes: [String; 6],
    pub textures: [String; 2],
    pub face: String,
    pub limbs: [String; 6],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum AvatarImport {
    CheckAccess,
    Detect,
    Import(AvatarRig),
    ImportLoaded(AvatarRig),
    Existing(ImportedAvatarTool),
    Apply(Box<AvatarConfiguration>),
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub enum AvatarImportUpdate {
    Allowed(bool),
    Detected(bool),
    Cancelled,
    Imported(Option<Box<AvatarConfiguration>>),
    Error(String),
}

/// The editor sends only local roots, classifications and the chosen options.
/// Serialized mesh bytes and the service job id stay in the edit DataModel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AvatarSetup {
    pub roots: Vec<(InstanceId, String)>,
    pub name: String,
    pub settings: String,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub enum AvatarSetupUpdate {
    Preview([u32; 2], Vec<u8>),
    Progress(String, f32),
    Inserted,
    Failed(String),
    Validation(Option<String>, Option<Vec<String>>),
}

pub const AVATAR_R15_PARTS: [&str; 15] = [
    "Head",
    "UpperTorso",
    "LowerTorso",
    "LeftUpperLeg",
    "LeftLowerLeg",
    "LeftFoot",
    "RightUpperLeg",
    "RightLowerLeg",
    "RightFoot",
    "LeftUpperArm",
    "LeftLowerArm",
    "LeftHand",
    "RightUpperArm",
    "RightLowerArm",
    "RightHand",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AvatarAsset {
    pub instance: InstanceId,
    pub right: Option<InstanceId>,
    pub kind: String,
    pub name: String,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct AvatarScene {
    pub avatar: Option<InstanceId>,
    pub parts: Vec<InstanceId>,
    pub origin: [f32; 3],
    pub animation: u64,
    /// Description slot, asset or Explorer id, local instance.
    pub equipment: Vec<(String, u64, bool)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AvatarViewport {
    pub scene: Option<Box<AvatarScene>>,
    pub playhead: f32,
    pub camera: [f32; 12],
    pub fov: f32,
    pub platform: [f32; 3],
    pub skin: Option<[f32; 3]>,
    pub size: [u16; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum DeprecatedOs {
    Windows,
    Mac,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub enum Message<'a> {
    Hello(Hello),
    OpenDocument {
        path: &'a str,
    },
    QueryChildren {
        parent: InstanceId,
        cursor: u64,
    },
    QueryProperties {
        id: InstanceId,
        cursor: u64,
    },
    ApplyTransaction {
        label: &'a str,
        #[serde(borrow)]
        edits: Batch<'a, Edit<'a>>,
    },
    Undo,
    Redo,
    SetCamera {
        /// Monotonic nanoseconds since the session clock origin.
        timestamp_ns: u64,
        transform: [f32; 12],
        vertical_fov: f32,
        focus_position: [f32; 3],
    },
    /// `scale` is the display's: the view is laid out in units of so many pixels. Zero by zero hides it.
    RequestFrame {
        width: u32,
        height: u32,
        scale: f32,
    },
    /// `save_as`: the engine asks for a file first, as it does for a place that has none yet.
    SaveDocument {
        save_as: bool,
    },
    StartPlay(PlayMode),
    StopPlay,
    Shutdown,
    DocumentOpened {
        root: InstanceId,
    },
    InstancesAdded(#[serde(borrow)] Batch<'a, Instance<'a>>),
    InstancesRemoved(#[serde(borrow)] Batch<'a, InstanceId>),
    PropertiesChanged(#[serde(borrow)] Batch<'a, Property<'a>>),
    TransactionCommitted,
    TransactionRejected {
        reason: &'a str,
    },
    FrameReady {
        sequence: u64,
        surface: Surface,
    },
    PlayStateChanged(PlayState),
    PlayMouseLock {
        locked: bool,
        by_rmb: bool,
    },
    BackendFault {
        code: u32,
        detail: &'a str,
    },
    Children {
        next: Option<u64>,
        #[serde(borrow)]
        items: Batch<'a, Instance<'a>>,
    },
    Properties {
        next: Option<u64>,
        #[serde(borrow)]
        items: Batch<'a, Property<'a>>,
    },
    /// The file the place is in now, or nothing when its save dialog was cancelled.
    DocumentSaved {
        path: &'a str,
    },
    HistoryState {
        can_undo: bool,
        can_redo: bool,
        dirty: bool,
    },
    Pick {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        mode: PickMode,
    },
    Picked {
        id: Option<InstanceId>,
        /// Raw viewport hits may lie below a collapsed Explorer branch.
        class: Option<String>,
        hit: Option<[f32; 3]>,
        gizmo: Option<PickGizmo>,
        cycle: Option<SelectionCycle>,
        /// A hover pick's ancestors, nearest first, as the guest hover tracker reports them.
        #[serde(borrow)]
        ancestors: Batch<'a, InstanceId>,
    },
    SetSelection(#[serde(borrow)] Batch<'a, InstanceId>),
    SelectionChanged(#[serde(borrow)] Batch<'a, InstanceId>),
    QueryCamera,
    CameraState(CameraState),
    QueryBounds(#[serde(borrow)] Batch<'a, InstanceId>),
    SelectionBounds {
        cframe: [f32; 12],
        size: [f32; 3],
        #[serde(borrow)]
        members: Batch<'a, SelectionMember>,
    },
    SearchInstances {
        query: &'a str,
        limit: u32,
    },
    SearchResults(#[serde(borrow)] Batch<'a, Instance<'a>>),
    QueryAccounts,
    AccountsState {
        #[serde(borrow)]
        active: Option<AccountInfo<'a>>,
        #[serde(borrow)]
        saved: Batch<'a, AccountInfo<'a>>,
    },
    SwitchAccount {
        user_id: u64,
    },
    AddAccount,
    LoginPage(LoginAction),
    /// The authorize URL the engine made for `LoginAction::Page`.
    LoginUrl(#[serde(borrow)] Secret<'a>),
    LoginReady,
    /// Nobody is signed in, or the engine asks for another account.
    LoginRequested {
        /// There was a sign-in, and Roblox no longer takes it.
        ended: bool,
    },
    SignOut,
    QueryNotifications,
    Notifications {
        unread_count: u32,
        #[serde(borrow)]
        items: Batch<'a, NotificationItem<'a>>,
    },
    MarkNotificationRead {
        id: &'a str,
    },
    SearchToolbox {
        tab: ToolboxTab,
        kind: AssetKind,
        sort: ToolboxSort,
        query: &'a str,
        inventory: Option<ToolboxInventory>,
        cursor: Option<&'a str>,
        limit: u32,
    },
    ToolboxResults {
        next: Option<&'a str>,
        total: u64,
        #[serde(borrow)]
        items: Batch<'a, AssetItem<'a>>,
    },
    InsertAsset {
        asset_id: u64,
        parent: Option<InstanceId>,
    },
    AssetInserted {
        asset_id: u64,
        #[serde(borrow)]
        ids: Batch<'a, InstanceId>,
    },
    ReadScript {
        id: InstanceId,
    },
    ScriptSource {
        id: InstanceId,
        source: &'a str,
    },
    WriteScript {
        id: InstanceId,
        source: &'a str,
    },
    /// Asks about a 1-based position of the text last sent with `AnalyzeScript`. `before` is that
    /// line up to the position, all a completion without the language server goes by. For a
    /// parameter hint it is the number of the form that is shown, to go on from there.
    AskScript {
        ask: ScriptAsk,
        id: InstanceId,
        line: u32,
        col: u32,
        before: &'a str,
    },
    /// `exact`: from the language server, so this is all that fits there.
    Completions {
        items: Vec<CompletionItem>,
        exact: bool,
    },
    /// The editor's text of a script, open from the first of these to `CloseScript`.
    AnalyzeScript {
        id: InstanceId,
        source: &'a str,
    },
    Diagnostics {
        id: InstanceId,
        #[serde(borrow)]
        items: Batch<'a, Diagnostic<'a>>,
    },
    RunCommand {
        code: &'a str,
    },
    OutputMessage {
        level: OutputLevel,
        timestamp_ms: u64,
        text: &'a str,
        /// The test DataModel that printed it; `None` for the edit DataModel.
        role: Option<PlayRole>,
    },
    SetBreakpoint {
        id: InstanceId,
        line: u32,
        enabled: bool,
    },
    BreakpointChanged {
        id: InstanceId,
        line: u32,
        enabled: bool,
    },
    DebugCommand(DebugAction),
    DebugStateChanged {
        paused: bool,
        script_id: Option<InstanceId>,
        line: u32,
        #[serde(borrow)]
        stack: Batch<'a, StackFrame<'a>>,
        /// The error a stop broke on, for Studio's exception popup.
        #[serde(borrow)]
        exception: Option<&'a str>,
    },
    PlayPeer {
        role: PlayRole,
        process: u64,
        rx: u64,
        tx: u64,
    },
    QueryPlugins,
    Plugins(#[serde(borrow)] Batch<'a, PluginInfo<'a>>),
    SetPluginEnabled {
        id: &'a str,
        enabled: bool,
    },
    ReloadPlugin {
        id: &'a str,
    },
    InstallPlugin {
        path: Option<&'a str>,
        asset_id: u64,
    },
    UninstallPlugin {
        id: &'a str,
    },
    PluginCommandsChanged {
        #[serde(borrow)]
        removed: Batch<'a, &'a str>,
        #[serde(borrow)]
        upserted: Batch<'a, PluginCommand<'a>>,
        /// None leaves the tool layout unchanged on action state updates.
        tools: Option<Batch<'a, PluginTool>>,
    },
    /// The backend echoes overlay commands only after successful activation.
    ActivatePluginCommand {
        uri: &'a str,
    },
    PluginWidgetsChanged {
        #[serde(borrow)]
        removed: Batch<'a, &'a str>,
        #[serde(borrow)]
        upserted: Batch<'a, PluginWidget<'a>>,
    },
    SetPluginWidgetOpen {
        id: &'a str,
        open: bool,
    },
    /// `scale` is the display's: the panel is laid out in units of so many pixels.
    RequestPluginFrame {
        id: &'a str,
        width: u32,
        height: u32,
        scale: f32,
    },
    PluginFrameReady {
        id: &'a str,
        sequence: u64,
        surface: Surface,
    },
    /// A point of the 3D view is in its units, one of a panel in its pixels.
    PluginInput {
        #[serde(borrow)]
        target: InputTarget<'a>,
        #[serde(borrow)]
        event: PluginInputEvent<'a>,
    },
    /// The menu in front, after its submenus; 0 when no menu is open any more.
    PluginMenuShown {
        menu: u64,
        #[serde(borrow)]
        items: Batch<'a, PluginMenuItem<'a>>,
    },
    ChoosePluginMenuItem {
        menu: u64,
        index: Option<u32>,
    },
    RelaunchRequested {
        args: &'a str,
    },
    CloudRequest {
        method: HttpMethod,
        url: &'a str,
        content_type: &'a str,
        body: &'a [u8],
    },
    CloudResponse {
        status: u16,
        body: &'a [u8],
    },
    OpenCloudPlace {
        universe_id: u64,
        place_id: u64,
    },
    ActivityEvent(&'a str),
    ActivityLink(u64, &'a str),
    ActivityTarget(u64, Option<InstanceId>),
    ActivityWatch(u64, bool),
    CloudState {
        universe_id: u64,
        place_id: u64,
        place_version: u32,
        creator_id: u64,
        creator_is_group: bool,
        team_create: bool,
    },
    PublishAs(PublishAs),
    PublishPlace {
        universe_id: u64,
        place_id: u64,
        publish: bool,
    },
    PublishFinished {
        success: bool,
        universe_id: u64,
        failure: PublishFailure,
        message: &'a str,
    },
    UploadAsset {
        kind: AssetKind,
        name: &'a str,
        path: &'a str,
        group_id: Option<u64>,
    },
    InsertCloudAsset {
        kind: AssetKind,
        asset_id: u64,
    },
    SetTeamCreate {
        enabled: bool,
    },
    QueryCollaborators,
    TeamCreate(TeamCommand),
    TeamStatus(u64, TeamStatus),
    Collaborators(#[serde(borrow)] Batch<'a, Collaborator<'a>>),
    QueryDrafts,
    Drafts(#[serde(borrow)] Batch<'a, Draft>),
    /// Watch token, script, new status (None on removal), current name.
    DraftChanged(u64, InstanceId, Option<DraftStatus>, &'a str),
    DraftCommand {
        action: DraftAction,
        #[serde(borrow)]
        ids: Batch<'a, InstanceId>,
    },
    /// Begin a named draft snapshot and live updates. Zero releases all subscriptions.
    DraftWatch(u64),
    /// Complete subtrees in parent-before-child order, split at the wire page size.
    QueryHierarchy(#[serde(borrow)] Batch<'a, InstanceId>),
    HierarchyPage {
        #[serde(borrow)]
        items: Batch<'a, Instance<'a>>,
        last: bool,
    },
    QueryCreatableClasses,
    CreatableClasses(#[serde(borrow)] Batch<'a, &'a str>),
    /// A script's source with its Name, ClassName and full name, for a script the shell may not have fetched: a
    /// plugin opened it (request 0), or the reply to `ReadScript`.
    ScriptOpened {
        id: InstanceId,
        name: &'a str,
        class: &'a str,
        path: &'a str,
        source: &'a str,
    },
    /// Once per reflected class, before the first page of values.
    PropertySchema {
        class: &'a str,
        members: Vec<PropertyDescriptor>,
    },
    InstanceMetadata {
        id: InstanceId,
        tags: Vec<String>,
        #[serde(borrow)]
        attributes: Batch<'a, Property<'a>>,
        #[serde(borrow)]
        components: Batch<'a, Property<'a>>,
        /// The engine refuses to change this instance's Parent.
        parent_locked: bool,
        /// Properties whose value differs from the class prototype, as Studio flags them.
        modified: Vec<String>,
    },
    /// Studio's visible property set, with schema and per-instance metadata.
    InspectProperties {
        id: InstanceId,
        cursor: u64,
    },
    /// One ChangeHistory recording for a handle gesture. An empty batch ends it.
    UpdateDrag {
        label: &'a str,
        #[serde(borrow)]
        edits: Batch<'a, Edit<'a>>,
    },
    QueryExplorerFilter {
        query: &'a str,
        #[serde(borrow)]
        roots: Batch<'a, InstanceId>,
        search: ExplorerSearch,
    },
    StopExplorerFilter,
    ExplorerFilterChanged,
    /// Parent-first search paths. Sibling lists are still fetched on expansion.
    ExplorerAncestry {
        #[serde(borrow)]
        items: Batch<'a, Instance<'a>>,
        last: bool,
    },
    ExplorerMatches {
        #[serde(borrow)]
        ids: Batch<'a, InstanceId>,
        progress: ExplorerProgress,
    },
    /// Return the sibling lists needed to reveal a selection made outside Explorer.
    QueryExplorerPath(InstanceId),
    QueryExplorerMenu {
        #[serde(borrow)]
        actions: Batch<'a, &'a str>,
        #[serde(borrow)]
        flags: Batch<'a, &'a str>,
        /// Subscribe while the popup is open. An empty action list ends the subscription.
        watch: bool,
    },
    ExplorerMenu {
        #[serde(borrow)]
        items: Batch<'a, ExplorerMenuItem>,
        flags: Vec<String>,
        scope: ContextSelection,
    },
    InvokeExplorerAction(&'a str),
    /// None selects the signed-in user. Zero requests a blank block description.
    InsertRig {
        outfit: Option<u64>,
        r6: bool,
    },
    Material(materials::MaterialRequest),
    Materials(Box<materials::MaterialCatalog>),
    MaterialPreviewed,
    Generation(materials::Generation),
    /// Find in Place requests only script paths. Reading the entire Explorer
    /// hierarchy would install a change observer on every instance.
    QueryScriptIndex,
    ScriptIndex {
        /// Id, full name, class, and how many bytes at the end of the full name are the name.
        #[serde(borrow)]
        paths: Batch<'a, (InstanceId, &'a str, &'a str, u32)>,
        limit: usize,
        live: bool,
        last: bool,
    },
    /// Ordered UTF-8 prefixes for a script request or reply larger than a frame.
    ScriptSourceChunk {
        id: InstanceId,
        source: &'a str,
    },
    /// Commit the preceding script chunks together, in one undo recording.
    ReplaceScripts {
        count: usize,
    },
    QueryScriptWindow {
        kind: ScriptWindow,
        id: InstanceId,
        query: &'a str,
    },
    ScriptRows(#[serde(borrow)] Batch<'a, ScriptRow>),
    NoSelectionBounds,
    EditProperties {
        name: &'a str,
        phase: PropertyPhase,
        #[serde(borrow)]
        edits: Batch<'a, Edit<'a>>,
    },
    QueryPropertyChoices {
        source: &'a str,
        id: InstanceId,
        name: &'a str,
    },
    PropertyPlayback(InstanceId, PropertyPlayback),
    PropertyChoices {
        source: String,
        names: Vec<String>,
        colors: Vec<u32>,
    },
    QueryRibbon {
        #[serde(borrow)]
        settings: Batch<'a, &'a str>,
        #[serde(borrow)]
        actions: Batch<'a, &'a str>,
    },
    RibbonCatalog {
        #[serde(borrow)]
        actions: Batch<'a, RibbonAction>,
        #[serde(borrow)]
        settings: Batch<'a, RibbonSetting>,
        #[serde(borrow)]
        states: Batch<'a, RibbonState>,
    },
    AvatarSettings(&'a str),
    AvatarSettingsState(&'a str),
    /// Native modeling tools exchange engine snapshots and batches of primitive edits.
    Modeling(&'a str),
    ModelingState(&'a str),
    ModerationAction {
        token: u64,
        action: &'a str,
    },
    ModerationDialog(&'a str),
    SetAudioMonitor {
        enabled: bool,
        metering: bool,
    },
    AudioFrame {
        peak: f32,
        #[serde(borrow)]
        nodes: Batch<'a, AudioNode>,
    },
    DiscoverAudio,
    AudioReferences {
        universe: u64,
        creator: u64,
        group: bool,
        permission_limit: Option<u32>,
        #[serde(borrow)]
        items: Batch<'a, AudioReference>,
        last: bool,
    },
    AudioCurve(AudioCurve),
    EditAudioCurve {
        directional: bool,
        dragging: bool,
        id: InstanceId,
        points: Option<Vec<[f32; 2]>>,
    },
    OpenAudioCurve {
        directional: bool,
        #[serde(borrow)]
        ids: Batch<'a, InstanceId>,
    },
    OpenPlayer(#[serde(borrow)] Batch<'a, InstanceId>),
    EditPlayer {
        id: InstanceId,
        action: PlayerAction,
    },
    Player {
        id: InstanceId,
        update: PlayerUpdate,
    },
    OpenDynamics(#[serde(borrow)] Batch<'a, InstanceId>),
    OpenEqualizer(#[serde(borrow)] Batch<'a, InstanceId>),
    Equalizer(EqualizerData),
    AudioSpectrum(Vec<f32>),
    FilterResponse {
        id: InstanceId,
        points: Vec<[f32; 2]>,
    },
    EditEqualizer {
        id: InstanceId,
        action: EqualizerAction,
    },
    Dynamics(DynamicsData),
    DynamicsPeaks([f32; 3]),
    EditDynamics {
        id: InstanceId,
        dragging: bool,
        bypass: bool,
        values: Option<[f32; 5]>,
        /// Starts or stops metering without editing the instance.
        analyze: Option<bool>,
    },
    /// Consecutive pieces of one oversized reply, including its original frame metadata.
    ReplyPart {
        bytes: &'a [u8],
        last: bool,
    },
    TerrainRequest(&'a str),
    TerrainResult(&'a str),
    ExplorerDecoration(ExplorerDecoration),
    ExplorerSuggestions {
        start: usize,
        values: Vec<String>,
        external: bool,
    },
    ExplorerSettings(ExplorerDefaults),
    ExplorerActionsChanged,
    ExplorerServices(Vec<String>),
    QueryStartPage,
    /// Batched string.find over the Start Page's registry names, in memory.
    StartPageFind {
        term: &'a str,
        names: Vec<String>,
    },
    StartPageMatches(Vec<String>),
    StartPage {
        user_id: u64,
        default_template: u64,
        local: &'a str,
        recent: &'a str,
        /// HomePage shows Tour3TutorialTile: `not isTutorialBannerClosed()`.
        tutorial: bool,
        /// `isTutorialBannerClosed()`: DiscoverKnowledgeFeeds adds the Studio Tour card.
        tour_card: bool,
        /// Pages adds Background agents with `GetEngineFeature("StudioAssistantPermissionsDefaultGrant")`.
        agents: bool,
        /// PageController shows TutorialPopup: `getDaysSinceFirstUserLogin() <= 1` and
        /// `not isTutorialPopupClosed()`.
        popup: bool,
        /// GamePage reads both OS warnings from StartPageService, Windows first.
        os_warning: Option<DeprecatedOs>,
    },
    OpenTemplate {
        universe_id: u64,
        place_id: u64,
    },
    TutorialLinks,
    TutorialClick {
        point: [f32; 2],
        size: [f32; 2],
        phase: TutorialPick,
    },
    TutorialLink(&'a str),
    BoxSelect {
        origin: [f32; 3],
        planes: [[f32; 4]; 4],
        #[serde(borrow)]
        extend: Batch<'a, InstanceId>,
        /// Alt held: shouldSelectSubPart flips.
        alt: bool,
    },
    QueryViewport {
        audio: bool,
        inactive: bool,
    },
    ViewportInfo(Box<ViewportInfo>),
    ToggleProjection,
    AnnotationRequest(&'a str),
    AnnotationNotes {
        play: bool,
        args: &'a str,
    },
    ShareAssetAccess(#[serde(borrow)] Batch<'a, u64>),
    PublishWithNotes {
        universe_id: u64,
        place_id: u64,
        publish: bool,
        title: &'a str,
        description: &'a str,
    },
    PreviewToolboxAudio(Option<u64>),
    SearchStoreImage {
        path: &'a str,
        parameters: &'a str,
    },
    /// Animation service request or response for the active document.
    Animation {
        json: &'a str,
    },
    QueryGuiLayout,
    GuiLayout {
        viewport: [f32; 2],
        #[serde(borrow)]
        objects: Batch<'a, GuiObject>,
    },
    QueryGuiHits([f32; 2]),
    GuiHits(#[serde(borrow)] Batch<'a, InstanceId>),
    QuerySliceSource(InstanceId),
    SlicePixels(SliceSource, #[serde(borrow)] &'a [u8]),
    SetSliceCenter(InstanceId, [f32; 4]),
    ReadTags {
        world: bool,
    },
    Tags {
        #[serde(borrow)]
        bytes: &'a [u8],
        last: bool,
    },
    EditTags(&'a str),
    /// The selected Style Editor item, and the flags (`GetEngineFeature/X`, or a fast flag
    /// defined false) and `Enum/X` item lists its menus depend on.
    ReadStyles {
        id: InstanceId,
        #[serde(borrow)]
        probes: Batch<'a, &'a str>,
    },
    Styles {
        #[serde(borrow)]
        bytes: &'a [u8],
        last: bool,
    },
    EditStyles(&'a str),
    DeviceSimulator {
        operation: &'a str,
        value: &'a str,
    },
    DeviceState(&'a str),
    TouchPositions(Option<[[f32; 2]; 2]>),
    PlayerEmulator(&'a str),
    PlayerChoices(&'a str),
    Controller(&'a str),
    ControllerMappings(&'a str),
    CreatorConfig(&'a str),
    InputActions(&'a str),
    InputModel(&'a str),
    QueryScene(SceneQuery),
    SceneSnapshot {
        data: &'a [u8],
        last: bool,
    },
    SelectScene {
        query: SceneQuery,
        #[serde(borrow)]
        keys: Batch<'a, &'a str>,
    },
    DebugCollections {
        contains: &'a str,
        action: CollectionAction,
    },
    /// Snapshot JSON. A request-zero frame has no body and signals SelectionChanged.
    Collections(&'a str),
    CollectionScript {
        id: InstanceId,
        line: u32,
    },
    CheckFlagEditor,
    CanEditFlags {
        allowed: bool,
        open: bool,
    },
    ReadFlags,
    FlagSnapshot {
        data: &'a [u8],
        last: bool,
    },
    RevealFlagOverrides,
    WriteFlagOverrides {
        json: &'a str,
        apply: bool,
    },
    FlagsSaved(bool),
    AssetImport(&'a str),
    /// Contiguous pages preceding AssetImport, CloudRequest, Localization, Mcp or SaveAssistant.
    AssetDataChunk(&'a [u8]),
    AssetExport(&'a str),
    ExportProgress(f32),
    ImportProgress(f64),
    AnimationExportRequested(bool),
    AutoReimport(InstanceId),
    DevAssetExport(bool),
    AssetResult {
        data: &'a [u8],
        last: bool,
    },
    Drag {
        label: &'a str,
        op: DragOp,
    },
    /// Writes a Studio setting the Explorer owns. `value` is JSON text.
    ExplorerSetting {
        key: &'a str,
        value: &'a str,
    },
    PublishAssetVersion {
        asset_id: u64,
        version: u64,
    },
    OpenSlice(InstanceId),
    EditorChanged(EditorSource),
    UnwatchEditor(EditorSource),
    /// A script that was opened is no longer in the place.
    ScriptGone(InstanceId),
    QueryGuiOcclusion(#[serde(borrow)] Batch<'a, InstanceId>),
    /// Snapping targets whose corners or center are covered: id and visible mask.
    GuiOcclusion(#[serde(borrow)] Batch<'a, [u64; 2]>),
    /// Move an instance's text into UIEditor's focused TextBox; zero releases its focus.
    EditGuiText(InstanceId),
    /// The TextBox lost focus and its text returned to the instance.
    GuiTextEdited(InstanceId),
    /// Raw sources of many scripts in one request, for project search.
    ReadScripts(#[serde(borrow)] Batch<'a, InstanceId>),
    /// SystemMenu.xml placeCloseAction: the engine asks about unsaved changes itself, then
    /// serves the Start Page, or with `exit` answers `PlaceClosed`.
    CloseDocument {
        exit: bool,
    },
    /// DialogManagerUIBridge:GetStateAsync() as JSON.
    DialogState(&'a str),
    /// `{uri, dmId, button, selected, suppress}` identifies the session and selected action
    /// for UserInteractedAsync. Older bridges use the accompanying 1-based `index`.
    DialogResponse(&'a str),
    /// Ribbon/Components/ControlsView: the action URI chosen in a split button.
    SetRibbonSetting {
        key: &'a str,
        option: &'a str,
    },
    /// Tour3TutorialTile: Start calls `StartPageService:startTutorial()`, close
    /// `setTutorialBannerClosed(true)`.
    TutorialTile {
        start: bool,
    },
    /// The engine closed the place for `CloseDocument { exit: true }`; Exit ends here.
    PlaceClosed,
    /// InsertCloudAsset with an AssetInsertFramework option: "asset" keeps the asset's saved
    /// position, "keyframes" inserts an Animation's KeyframeSequence.
    InsertCloudAssetAs {
        kind: AssetKind,
        asset_id: u64,
        mode: &'a str,
    },
    /// Toolbox insertAudio and insertVideo: a Sound or VideoFrame named for the asset, in the
    /// first selected instance or Workspace.
    InsertMedia {
        kind: AssetKind,
        asset_id: u64,
        name: &'a str,
    },
    /// Ribbon/useWindowTitle: WindowChromeController's title, on start and on every change.
    WindowTitle(String),
    /// Ribbon/IconHelper: the icon Studio rendered for an action, by its `rbxtemp://` content.
    QueryActionIcon {
        uri: &'a str,
        icon: &'a str,
    },
    /// Its RGBA rows.
    ActionIcon {
        uri: &'a str,
        size: [u32; 2],
        pixels: &'a [u8],
    },
    /// PluginManagement's ManagementApp: a `{op, asset, ...}` request, and the installed cloud
    /// and local plugins it answers with.
    PluginManagement {
        json: &'a str,
    },
    /// Ribbon/RibbonDefinitionProvider's tab layout and custom tabs: `{tabs}` to save, or `{}`
    /// to read. The reply lists the saved tabs in order.
    RibbonLayout {
        json: &'a str,
    },
    /// Shell to backend: a ConvertToPackage operation. Backend to shell: the dialog opened
    /// for the selection, with the suggested asset name.
    AssetConfig(&'a str),
    /// Backend to shell: the engine opened a file dialog. `mode`: 0 a folder, 1 a file,
    /// 2 several files, 3 a file to save; `filter` is Qt's `Name (*.x);;...` list. The frame has a
    /// request number of its own, which the answer repeats.
    FileDialog {
        mode: u8,
        caption: &'a str,
        dir: &'a str,
        filter: &'a str,
    },
    /// Shell to backend: the paths chosen in that dialog, one per line; empty when cancelled.
    FileDialogResult(&'a str),
    /// Shell to backend: a LocalizationTools operation. Backend to shell: its state.
    Localization(&'a str),
    /// Shell to backend: read Ribbon's useUpdateState. Backend to shell: UpdateManagerBridge's
    /// Enum.UpdateState name and GetCanAutoUpdateAsync, again whenever either changes.
    UpdateStatus(&'a str, bool),
    /// Studio Settings, as JSON: the registry's headers walked and translated, settings
    /// values read or one written, or the store reset or saved.
    StudioSettings(&'a str),
    StudioSettingsState(&'a str),
    /// Beta Features, as JSON: shell to backend each feature's FFlag and URL RVAs, backend to
    /// shell whether each FFlag is on and its URL.
    BetaFeatures(&'a str),
    /// Tutorials' tour runner (`tour.luau`): `{"start": steps}` or a TourWidget action.
    Tour(&'a str),
    /// Edit camera pose sampled by TutorialStep, and whether it reached the target.
    TourCamera([f32; 12], bool),
    /// The tour runner's state for TourWidget (JSON).
    TourState(&'a str),
    /// Bind the play client's humanoid state for the tour's Avatar step.
    TourPlay,
    /// Shell to backend: Play Solo's Client/Server toggle.
    TogglePlayFocus,
    /// Backend to shell: the test DataModel on view serves the document's panels from this
    /// root; the edit document's return when the test stops.
    PlayFocus {
        root: InstanceId,
        role: Option<PlayRole>,
    },
    /// Backend to shell: a box of the engine's. `icon` is QMessageBox::Icon, `buttons` its
    /// StandardButtons and `default` the default one, 0 for none. A `popup` is Studio's
    /// RbxQt::DEPRECATED_PopupMessageBox. Its `icon` is the kind (1 warning, 2 alert).
    /// Its title may be empty. `check` is a do-not-ask check box's state.
    /// `labels` name the buttons of Studio's RESTRICTED_RuiDialog (the restart question) in
    /// layout order: button `i` is `1 << i`, and `details` is its warning. A QMessageBox's
    /// `details` is its informative text. For a QMessageBox or popup with custom buttons,
    /// `custom_escape` holds the one-based index of its Escape button (0 for none, so
    /// a popup rejects without clicking a button),
    /// and `labels` holds all the captions in layout order. For StandardButtons,
    /// translated captions (if supplied) follow ascending button bits, including mnemonic markers.
    MessageBox {
        icon: u8,
        title: &'a str,
        text: &'a str,
        buttons: u32,
        default: u32,
        popup: bool,
        custom_escape: Option<u32>,
        /// ButtonRole in layout order for a named QMessageBox.
        custom_roles: &'a [u8],
        details: &'a str,
        check: Option<bool>,
        #[serde(borrow)]
        labels: Batch<'a, &'a str>,
    },
    /// Shell to backend: the StandardButton or named button that answered it, with `MESSAGE_BOX_CHECKED` when
    /// the box's check box was checked.
    MessageBoxResult(u32),
    /// Backend to shell: CancellableDialog's MainPlugin state as JSON, again on every
    /// CancellableDialogManager signal. Shell to backend: the session and OnCancel.
    CancellableDialog(&'a str),
    /// Shell to backend: the text between a Color3 constructor's parentheses. Backend to shell:
    /// the first three values Studio's ColorPickerWidget chunk returns for it, each a number's
    /// tostring or empty, comma-separated.
    Color3Args(&'a str),
    /// TutorialPopup's onClose: `StartPageService:setTutorialPopupClosed(true)`.
    TutorialPopupClosed,
    /// Shell to backend: the dragger's handle adornments for the next frame in world space, 22
    /// numbers each: kind (cylinder, cone, box, sphere, axis guide, arc), CFrame (12), Radius,
    /// Height and InnerRadius or box Size or guide half-vector, Color3, Transparency,
    /// AlwaysOnTop (0 or 1) and ZIndex (Angle in degrees for arcs at ZIndex 0).
    /// Edit Pivot appends a visible ring [x, y, hover] or a hidden ring flag (0 idle, 1 dragging).
    /// None takes them all away.
    Handles(Batch<'a, f32>),
    /// McpServerTab, as JSON. Shell to backend: `{"open": docs default}` on mount,
    /// `{"set": item, "value": bool}` or `{}` to read. Backend to shell: any of `settings` (the
    /// Assistant's MCP settings, again on every change), `failed` (the item a set could not
    /// change), `docs`, and `setup` (SetUpMCPServerAsync's instructions; not sent yet).
    /// The Permissions tab reads AssistantPermissionsBridge: `{"perms": {"load": "user" |
    /// "group"}}` answers `{"perms": {available, presets, requests, hideNetwork, files, default,
    /// account, failed}}`, `{"perms": {"universe": id, "owned": bool}}` answers `{"perms":
    /// {universe, status, canManage, grant}}`, and PermissionsChanged sends `{"perms":
    /// {"changed": scopes}}`. The explicit Save action sends `{"perms": {"save": plan, "seq": n}}`
    /// and receives `{"perms": {"saved": bool, "seq": n}}` before rereading the affected grants.
    Mcp(&'a str),
    /// Customize Shortcuts, as JSON: backend to shell Studio's RobloxInputConfigDialog as its
    /// hidden widgets hold it, again after each input; shell to backend an input to them.
    InputConfig(&'a str),
    /// Batched multi-selection inspection: intersected properties and non-empty metadata.
    InspectSelection(#[serde(borrow)] Batch<'a, InstanceId>),
    /// Replace the set of viewed Explorer rows. Keep subscriptions for the overlap.
    WatchExplorerRows(#[serde(borrow)] Batch<'a, InstanceId>),
    StreamExplorerInstance(InstanceId),
    Emulate(emulation::Request),
    Emulated(emulation::Update),
    /// Explorer uses the engine's active selection and records successful moves together.
    DropExplorerSelection(InstanceId),
    RenameExplorerInstance(InstanceId, &'a str),
    /// Fit the Avatar Settings preview row to the edit camera with this spacing.
    PlaceAvatarPreviews(i32),
    /// SecurityController values on the specified edit place. Replies use CloudResponse.
    PlaceSecurity(u64, PlaceSecurity),
    /// Not sent any more. Recordings hold each message by its number.
    PlaceVersionCopy(u64, u64, u64),
    ExportAccessories(AccessoryExport),
    AccessoryExportAllowed(bool),
    ConfirmNonAccessoryExport,
    DynamicHead(DynamicHeadRequest),
    DynamicHeadState(DynamicHeadUpdate),
    CageMesh(CageMeshAction),
    CageMeshAllowed(bool),
    /// LegacyChatDeprecation/MainPlugin's isForkedOrCustom and StudioLocaleId, then the
    /// dialog's secondary action in the active edit DataModel.
    LegacyChatDeprecation(bool, &'a str),
    SelectChatVersion,
    ImportAvatar(AvatarImport),
    AvatarImportState(AvatarImportUpdate),
    FitAccessory(AccessoryFit),
    AccessoryFitState(AccessoryFitUpdate),
    TestAvatarSetup(Option<InstanceId>),
    AvatarSetupTestReady,
    BreakpointDetails(BreakpointDetails),
    EditBreakpoint {
        id: InstanceId,
        line: u32,
        edit: BreakpointEdit,
    },
    AnimatedImageImporter {
        menu: bool,
        open: bool,
    },
    AssetVersionTypes(Vec<String>),
    /// InsertObjectModel tests its unparented candidates against the live parent.
    QueryInsertRecommendations(InstanceId, #[serde(borrow)] Batch<'a, &'a str>),
    InsertRecommendations(#[serde(borrow)] Batch<'a, (&'a str, bool)>),
    QueryRigMappings(RigQuery),
    ReadAnimationClip(InstanceId, &'a str),
    LogSuperTemplateEvent,
    SuperTemplateResult(bool),
    /// Subscribe to StudioNotificationManager while the Assistant panel is mounted.
    WatchAssistant(bool),
    /// Watch the Toolbox policy and its optional list-view experiment while open.
    WatchToolbox {
        open: bool,
        action: Option<u8>,
        /// None disables asset rows. False uses the MarketplaceModelsListView experiment.
        all_users: Option<bool>,
    },
    /// None dismisses the callout from either side.
    ConnectionIndicator(Option<Box<ConnectionCallout>>),
    /// Focused camera ZoomToExtents on the current audio and spatial selection.
    FrameAudioSources,
    /// Gen3d edit-session commands and view updates.
    Gen3d(&'a str),
    QueryAudioWheel(AudioWheel),
    AudioWheel(AudioWheel, bool),
    ConstraintTool {
        active: bool,
        redraw: bool,
    },
    SceneChanged,
    /// Remove an audio billboard's source, members and selected ancestors.
    DeselectAudio(#[serde(borrow)] Batch<'a, InstanceId>),
    DragSelect(SelectionDrag),
    /// Footer's standalone event stream and user actions.
    Footer(&'a str),
    SaveAssistant(&'a str),
    SelectAssistantImage,
    InboxCommand(InboxCommand),
    InboxEvent(u64, InboxEvent),
    AutoSetup(Option<Box<AvatarSetup>>),
    AutoSetupState(AvatarSetupUpdate),
    AvatarViewport(Option<Box<AvatarViewport>>),
    AvatarSave(Vec<AvatarAsset>, bool),
    AvatarValidation(InstanceId, bool),
    CollaborationJoin(&'a str),
    DraftSnapshot(#[serde(borrow)] Batch<'a, (Draft, String)>),
    QuickSignIn(bool),
    VersionSummary {
        token: u64,
        place: u64,
        date: Option<&'a str>,
    },
    /// ScriptDocument's one-based cursor and anchor (line, UTF-8 byte column). From the shell also
    /// the first and the last line on view.
    ScriptSelection(InstanceId, [u32; 4], [u32; 2]),
    WatchAssetSearch(u64),
    ManageCollaborators(ManageCollaborators),
    /// Like InspectSelection, without changing which instances the Properties panel watches.
    InspectGroup(#[serde(borrow)] Batch<'a, InstanceId>),
    /// The schema rows Studio hides for the inspected selection as its instances are now.
    HiddenProperties(Vec<String>),
    /// Edit's local or cloud plugin holding the exclusive mouse, on change.
    PluginMouse(#[serde(borrow)] Option<&'a str>),
    DeactivatePlugin(&'a str),
    /// Save the viewport on view, headless by drawing it. Answered by `Captured`.
    #[serde(borrow)]
    Capture(Capture<'a>),
    Captured(Captured),
    /// One more frame, and the capture that came with this number is over.
    FinishCapture(u64),
    /// Keep the engine stepping for this many milliseconds although nothing is pending.
    KeepStepping(u32),
    /// The `roblox-studio-auth:` URL Roblox's page ended with, for the engine.
    LoginAnswer(#[serde(borrow)] Secret<'a>),
    /// Roblox does not answer: the engine keeps the saved sign-in and tries it again by itself.
    LoginWaiting(LoginWait),
    /// The engine's own words for a sign-in that did not work, or empty.
    LoginFailed(&'a str),
    /// An open plugin widget changed since its last frame was asked for; with no id, what plugins
    /// show over the 3D view did.
    PluginWidgetChanged(&'a str),
    /// The names of the steps that Undo and Redo would take now, sent before their `HistoryState`.
    HistorySteps(&'a str, &'a str),
    /// Sent after a `FrameReady` that misses something the engine still loads or builds, such as a
    /// texture or the mesh of changed terrain. It goes on only with the frames asked for.
    Unsettled,
    /// Where these objects are now, answered by `GuiLayout` with only them.
    QueryGuiRects(#[serde(borrow)] Batch<'a, InstanceId>),
    ScriptHover(Option<ScriptHover>),
    ScriptSignatures(Option<ScriptSignatures>),
    /// Ends what the first `AnalyzeScript` of a script began.
    CloseScript(InstanceId),
    /// The focused TextBox of the 3D view: left, top, width, height in its pixels.
    TextFocus(Option<[f32; 4]>),
    /// This property changed, and the change history does not record it: no undo step.
    NotUndoable(&'a str),
    /// The engine wrote this recovery copy of the open place.
    RecoveryCopy(&'a str),
    /// The pointer came over or left something a plugin shows over the 3D view that takes the mouse.
    PluginHover(bool),
    /// `Plugin:StartDrag` began or ended: while it is on, `PluginInput` goes to the panel under the
    /// pointer. From the frontend, `false` calls it off.
    PluginDrag(bool),
    /// Edits moved these breakpoints of a script: each one's line from before and its new line.
    MoveBreakpoints {
        id: InstanceId,
        #[serde(borrow)]
        moves: Batch<'a, (u32, u32)>,
    },
    /// The engine does not wait for an answer to the newest box any more.
    MessageBoxGone,
    /// The engine asks for the window that saves (false) or publishes the place to Roblox. A close
    /// that wanted to save the place there has ended.
    UploadAsked(bool),
    /// The user's browser handed Roblox's answer to the engine.
    LoginAnswered,
    /// Studio's theme changed, by a script or a plugin too.
    StudioTheme(&'a str),
    /// The engine's main thread does not answer: add what its threads do to this crash file.
    Stacks(&'a str),
    /// Keys, text, mouse and touch for the running test: `events` of `input` in docs/HEADLESS.md, as
    /// JSON. `TransactionCommitted` comes after the last one.
    PlayInput {
        events: &'a str,
        /// The id of a plugin's panel, or empty for the viewport.
        panel: &'a str,
    },
    /// An `OutputMessage` the engine itself says, or one with instances: where the name of each
    /// begins, its length and its number for `SelectPrinted`; or one with tables: where each begins
    /// and its address, the upper half first; or one of a script: its guid and the line.
    LogMessage {
        level: OutputLevel,
        timestamp_ms: u64,
        text: &'a str,
        role: Option<PlayRole>,
        engine: bool,
        #[serde(borrow)]
        names: Batch<'a, [u32; 3]>,
        #[serde(borrow)]
        tables: Batch<'a, [u32; 3]>,
        source: Option<(&'a str, u32)>,
    },
    /// Select a printed instance in the DataModel on view.
    SelectPrinted(u32),
    /// Where a name is declared: a 1-based place in a script, no script (0) for nowhere, or a page
    /// of Roblox's documentation.
    ScriptDeclaration {
        id: InstanceId,
        line: u32,
        col: u32,
        link: &'a str,
    },
    /// What a plugin's drag shows: its picture, the spot in it that the pointer holds, and its own
    /// pointer. Rows of BGRA, one after the other; a size of 0 for none.
    PluginDragLook {
        spot: [i32; 2],
        sizes: [[u16; 2]; 2],
        pixels: &'a [u8],
    },
    /// A TextBox of a panel got the keyboard, with where it is in the panel's units, or gave it up.
    PluginTextFocus {
        id: &'a str,
        area: Option<[f32; 4]>,
    },
    /// The tool of the ribbon, by the name of Studio's action, and whether it works in the object's
    /// own space: plugins ask for both.
    RibbonTool {
        action: &'a str,
        local: bool,
    },
    /// Studio's window "Commit Scripts" asks for the message of the drafts being committed: its
    /// title, the header over the scripts, the message's hint, Commit and Cancel. `FileDialogResult`
    /// answers it with a line break and the message, or nothing for Cancel.
    CommitScripts(#[serde(borrow)] [&'a str; 5]),
    /// The name and the full name of a script that lines of Output came from.
    LogScript {
        guid: &'a str,
        name: &'a str,
        path: &'a str,
    },
    /// The place's script with this guid, in a `ScriptIndex`: none for a copy a test made.
    FindScript(&'a str),
    /// What `RequestFrame` will ask for once the device that is simulated now has ended.
    ViewBehind {
        width: u32,
        height: u32,
        scale: f32,
    },
    /// The pointer rests on Play: read what a test with that many copies of the place needs first.
    /// 0 lets it go again.
    PreparePlay(u8),
    /// Backend to shell: a script of the place next to its draft, for `DraftAction::ShowDiff`.
    ScriptDiff {
        name: &'a str,
        old: &'a str,
        new: &'a str,
    },
    /// Studio's windows that take somebody else's text into a draft, as JSON: backend to shell what
    /// the one on top holds, null without one; shell to backend an input for it.
    MergeDrafts(&'a str),
    /// The window draws on the adapter with this LUID from now on, with a device that has none of
    /// the pictures it was given. From the frontend.
    DrawOn(u64),
    /// Reload Script: what the running test has of a script starts anew with this text. A test
    /// process does not know the ids of the place, but its scripts by their full names.
    ReloadScript {
        id: InstanceId,
        path: &'a str,
        source: &'a str,
    },
    /// The person is at Renium and has this process's view in front of them, or no longer. From the
    /// frontend.
    InFront(bool),
    /// Backend to shell: whether a script waits for a click before it can be changed, as one of an
    /// unchanged package does.
    ScriptLocked(InstanceId, bool),
    /// Studio asks headless whether to keep Play edits. MessageBoxResult answers Yes (1) or No (2).
    KeepScriptChanges,
    /// The JSON returned by a headless command, which can finish after the command bar yields.
    CommandResult(&'a [u8]),
    /// Cancel a pending Solo toggle. The engine replies with this if it hasn't
    /// pressed the button yet. Otherwise the new view arrives as PlayFocus.
    CancelPlayFocus,
    /// Studio has started drawing a still or taken another frame of a recording.
    DrawingPicture,
    /// Ask the active DataModel to answer with its instance count on its next step.
    QueryInstanceCount,
    /// Is a test already requested, even before its first step reports Starting?
    CheckPlay,
    /// `RunCommand` for one side of a Solo test, whichever is on view.
    RunBeside {
        side: PlayRole,
        code: &'a str,
    },
    /// Private directory for the copy of the next server test, before the server opens it.
    PrepareTestCopy(&'a str),
    /// The early player exited before receiving Studio's command. Its replacement
    /// keeps the original one-based client number in the headless driver.
    ReplacePlayer {
        number: u8,
        process: u64,
        rx: u64,
        tx: u64,
    },
    /// Put in what an earlier session of Team Create left in a [`TEAM_CHANGES`] file. The answer is a
    /// fault that names what could not be.
    PutBack {
        path: &'a str,
    },
    /// A step in headless Edit changed something the place saves, even if already dirty.
    Edited {
        at: u64,
    },
    /// Like `PrepareTestCopy`, for the place Studio passes to an in-process test.
    PrepareSoloCopy(&'a str),
    /// Full client count for a test a plugin starts through StudioTestService.
    PrepareServer {
        clients: u8,
        copy: Option<&'a str>,
    },
    /// Studio marked a Team Create place (true). The next step either reports
    /// Edited or withdraws the mark for the editor's own camera or services (false).
    TeamMark(bool),
    // New messages go here: recorded frames (renium-oracle/corpus, place.rec) hold each one's number.
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Frame<'a> {
    /// Zero for unsolicited events, otherwise echoes the request.
    pub request: u64,
    pub document: u64,
    pub revision: u64,
    #[serde(borrow)]
    pub message: Message<'a>,
}

#[derive(Debug, PartialEq)]
pub enum Error {
    Version,
    Release,
    Capability,
    BufferTooSmall,
    TooLarge,
    Malformed,
}

/// Encode directly into a reusable transport buffer, including the length prefix.
pub fn encode<'a>(frame: &Frame<'_>, out: &'a mut [u8]) -> Result<&'a [u8], Error> {
    let (header, body) = out
        .split_at_mut_checked(HEADER)
        .ok_or(Error::BufferTooSmall)?;
    let len = postcard::to_slice(frame, body)
        .map_err(|_| Error::BufferTooSmall)?
        .len();
    if len > MAX_PAYLOAD {
        return Err(Error::TooLarge);
    }
    header.copy_from_slice(&(len as u32).to_le_bytes());
    Ok(&out[..HEADER + len])
}

/// Only used after a reply overflows the normal reusable transport buffer.
pub fn encode_body(frame: &Frame<'_>) -> Result<Vec<u8>, Error> {
    let len = postcard::experimental::serialized_size(frame).map_err(|_| Error::Malformed)?;
    let mut body = vec![0; len];
    postcard::to_slice(frame, &mut body).map_err(|_| Error::Malformed)?;
    Ok(body)
}

/// Returns None for an incomplete stream prefix. Consume exactly the returned byte count.
pub fn decode(input: &[u8]) -> Result<Option<(Frame<'_>, usize)>, Error> {
    let Some(header) = input.first_chunk::<HEADER>() else {
        return Ok(None);
    };
    let len = u32::from_le_bytes(*header) as usize;
    if len > MAX_PAYLOAD {
        return Err(Error::TooLarge);
    }
    let Some(body) = input.get(HEADER..HEADER + len) else {
        return Ok(None);
    };
    Ok(Some((decode_body(body)?, HEADER + len)))
}

pub fn decode_body(body: &[u8]) -> Result<Frame<'_>, Error> {
    let (frame, tail) = postcard::take_from_bytes(body).map_err(|_| Error::Malformed)?;
    if !tail.is_empty() {
        return Err(Error::Malformed);
    }
    Ok(frame)
}
