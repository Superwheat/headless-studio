//! Native input emulation. Recording JSON stays in the backend across DataModels.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PartyAction {
    PlayerCount(u8),
    Enable(bool),
    Create,
    Delete(String),
    Assign(i64, String),
    Close,
}

#[derive(Default, Debug, PartialEq, Serialize, Deserialize)]
pub struct PartyConfig {
    pub enabled: bool,
    pub count: u8,
    pub parties: Vec<(String, Vec<i64>)>,
    pub unassigned: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub device_id: String,
    pub orientation: String,
    pub resolution: [u32; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InspectorTarget {
    pub channel: u8,
    pub bridge: String,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Inspect {
    Discover,
    Disconnect,
    Attach(InspectorTarget),
    Close(InspectorTarget),
    Children(InspectorTarget, String),
    Branch(InspectorTarget, String),
    Fields(InspectorTarget, String, u32, String),
    Picking(InspectorTarget, bool),
    Highlight(InspectorTarget, Option<String>),
    OpenPath(InspectorTarget, String),
    Profile(InspectorTarget, RoactProfile),
    Trace { path: String, line: u32 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RoactProfile {
    Record(bool),
    Get {
        components: [f64; 2],
        events: [f64; 2],
    },
    Clear,
    Search(String),
    Filter(bool),
    Sort {
        events: bool,
        index: u8,
        descending: bool,
    },
    Select(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Rodux {
    Clear,
    Fill(u32),
    Revert(u32),
    Undo(u32),
    Redo(u32),
    Observe(bool),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum StoryCommand {
    Embed(bool),
    RunTests { story: u64, book: u64 },
    Explore(Vec<StoryObject>),
}

/// One-based parent index, with zero denoting the story container.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoryObject {
    pub parent: usize,
    pub name: String,
    pub text: Option<String>,
    pub button: bool,
    pub style: StoryStyle,
    pub size: ([f32; 2], bool),
    pub position: ([f32; 2], bool),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoryStyle {
    pub visible: bool,
    pub background: u32,
    pub transparency: f32,
    pub ink: u32,
    pub font: f32,
}

/// ViewSelector has its own controls until the separate StudioCameraUI takes over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum CameraPanel {
    #[default]
    Studio,
    Slider,
    Axis,
    AxisOrtho,
}

impl CameraPanel {
    pub fn axis(self) -> bool {
        matches!(self, Self::Axis | Self::AxisOrtho)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Request {
    Party(PartyAction),
    PublishFlags,
    Access,
    RobloxEvent([String; 3]),
    Memory {
        key: String,
        value: Option<String>,
    },
    WatchDevice(bool),
    List,
    Load(String),
    Save(Option<String>),
    Start {
        playback: bool,
        device: Option<Device>,
        filters: [bool; 5],
    },
    Stop {
        playback: bool,
    },
    PlayerSettings {
        preroll: Option<bool>,
        region: Option<String>,
    },
    DeviceEmulator(DeviceEdit),
    Inspector(Inspect),
    Rodux(Rodux),
    WatchPlayer(bool),
    CameraModel(Option<bool>),
    CameraSpeed {
        orbit: bool,
        value: f32,
    },
    ForceProperty(Option<(u8, f64)>),
    Storybook(StoryCommand),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum DeviceEdit {
    Read,
    Quality(u8),
    Lag(f64),
    MultiTouch(bool),
    Close,
}

#[derive(Default, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeviceState {
    pub quality: u8,
    pub maximum: u8,
    pub lag: f64,
    pub touch: Option<bool>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub enum PlayerChange {
    Enabled(bool),
    Preroll(bool),
    Region(String),
    Locale(String),
    Pseudo(bool),
    Elongate(u8),
    Custom(bool),
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub enum Update {
    PartyAvailable(bool),
    PublishBranchUi {
        enabled: bool,
        unified: bool,
    },
    Party(PartyConfig),
    Internal(bool),
    Device(Device),
    Files(Vec<String>),
    Loaded {
        name: String,
        device: Device,
        seconds: f64,
        events: usize,
    },
    Ready,
    Recording,
    Playing,
    Recorded(usize),
    Ended,
    Error(String),
    DeviceEmulatorAvailable(bool),
    DeviceEmulator(DeviceState),
    PlayerSettings {
        preroll_default: bool,
        track_expansion: bool,
        automatic: bool,
    },
    Inspector(u8, String),
    RoduxEnabled(bool),
    RoduxPackets(String),
    Player(PlayerChange),
    DeviceFlags {
        client_only: bool,
        wheel: bool,
        hints: bool,
    },
    ForceAvailable(bool),
    VrStatus {
        device: String,
        enabled: bool,
    },
    Forces([f64; 15]),
    CameraUi {
        panel: CameraPanel,
        speed_tip: bool,
        industry: bool,
        locked: bool,
        speed: f32,
        orbit: f32,
    },
    ShowCameraSpeed,
    CameraFocus([f32; 3]),
    Storybook(Result<Option<bool>, String>),
}
