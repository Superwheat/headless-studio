//! UserInputPlayback's edit/play DataModel bridge. Keep the selected JSON byte-for-byte
//! for StartPlayingJSON and keep unsaved captures out of the place until Save.
use super::*;
use renium_ipc::emulation::{Device, Request, Update};
use renium_ipc::{Message, PlayRole};

pub(super) mod camera_ui;
mod device_emulator;
mod force_vis;
mod inspector;
mod multitouch;
mod party;
pub(super) mod rodux;
mod storybook;
mod visualizer;
mod vr_status;

static SELECTED: Mutex<Option<Arc<str>>> = Mutex::new(None);
static CAPTURE: Mutex<Option<String>> = Mutex::new(None);

fn emit(request: u64, update: Update) {
    send(request, Message::Emulated(update));
}

fn internal(s: S) -> bool {
    let allowed = s.method(
        s.service(c"StudioService"),
        c"HasInternalPermission",
        1,
        |_| 0,
    );
    unsafe { (api().toboolean)(s.0, allowed) != 0 }
}

pub(super) fn flag(l: L, method: &'static CStr, name: &str) -> bool {
    let mut enabled = false;
    let _ = run(l, |t| {
        let s = S(t);
        let value = s.method(s.global(c"game"), method, 1, |s| {
            s.str(name);
            1
        });
        enabled = unsafe { (api().toboolean)(t, value) != 0 };
    });
    enabled
}

// Bin/defineLuaFlags runs before the first read, even for public plugins.
pub(super) fn plugin_flag(l: L, name: &str) -> bool {
    define_flag(l, name);
    flag(l, c"GetFastFlag", name)
}

pub(super) fn execute(l: L, request: u64, op: Request) {
    if matches!(op, Request::PublishFlags) {
        let enabled =
            plugin_flag(l, "PlaceBranchUI") && flag(l, c"GetEngineFeature", "BranchServiceEnabled");
        return emit(
            request,
            Update::PublishBranchUi {
                enabled,
                unified: flag(l, c"GetEngineFeature", "StudioUnifiedPublishAction"),
            },
        );
    }
    if matches!(op, Request::CameraModel(_) | Request::CameraSpeed { .. }) {
        return camera_ui::execute(l, request, &op);
    }
    if let Request::ForceProperty(edit) = op {
        return force_vis::execute(l, request, edit);
    }
    if let Request::WatchPlayer(enabled) = op {
        let _ = run(l, |t| {
            let s = S(t);
            const SLOT: &CStr = c"renium.playerChanged";
            disconnect(s, &[SLOT]);
            if enabled {
                let player = s.service(c"PlayerEmulatorService");
                connect_signal(s, s.field(player, c"Changed"), player_changed);
                s.set(REGISTRY, SLOT);
            }
        });
        return;
    }
    if let Request::PlayerSettings {
        preroll: choice,
        ref region,
    } = op
    {
        let preroll_default = plugin_flag(l, "PlayerEmulatorPrerollAdDefaultOn");
        let track_expansion = plugin_flag(l, "PlayerEmulatorDropdownOpenedStateTrackingEnabled");
        // loader pc132–147 and PrerollAdPreference.apply, independent of dock visibility.
        if (preroll_default || choice == Some(true))
            && flag(l, c"GetEngineFeature", "StudioPrerollAdSimulation")
        {
            let _ = run(l, |t| {
                let s = S(t);
                let edit = s.method(s.service(c"RunService"), c"IsEdit", 1, |_| 0);
                if unsafe { (api().toboolean)(t, edit) } == 0 {
                    return;
                }
                let player = s.service(c"PlayerEmulatorService");
                let current = s.field(player, c"PrerollAdEnabled");
                let value = choice.unwrap_or(preroll_default);
                if (unsafe { (api().toboolean)(t, current) } != 0) != value {
                    unsafe { (api().pushboolean)(t, c_int::from(value)) };
                    s.set(player, c"PrerollAdEnabled");
                }
            });
        }
        // A saved test profile can be active with its dock closed. Restoring
        // it only needs this region's policy mode, not the picker catalogs.
        let mut automatic = false;
        if let Some(region) = region {
            let _ = run(l, |t| {
                let s = S(t);
                let value = s.method(
                    s.service(c"PlayerEmulatorService"),
                    c"RegionCodeWillHaveAutomaticNonCustomPolicies",
                    1,
                    |s| {
                        s.str(region);
                        1
                    },
                );
                automatic = unsafe { (api().toboolean)(t, value) != 0 };
            });
        }
        return emit(
            request,
            Update::PlayerSettings {
                preroll_default,
                track_expansion,
                automatic,
            },
        );
    }
    if let Request::DeviceEmulator(edit) = op {
        return device_emulator::execute(l, request, edit);
    }
    if let Request::Party(action) = &op {
        return party::execute(l, request, action);
    }
    if matches!(op, Request::Access) {
        camera_ui::execute(l, request, &op);
        vr_status::mount(l);
        rodux::OPEN.store(false, Release);
        SELECTED.lock().unwrap().take();
        CAPTURE.lock().unwrap().take();
        let mut allowed = false;
        let _ = run(l, |t| allowed = internal(S(t)));
        emit(
            request,
            Update::DeviceEmulatorAvailable(device_emulator::available(l, true)),
        );
        emit(
            request,
            Update::DeviceFlags {
                client_only: plugin_flag(l, "EnableDeviceSimulatorClientViewportOnly"),
                wheel: plugin_flag(l, "DeviceSimulatorWheelCycleDevice"),
                hints: plugin_flag(l, "DeviceSimulatorDropdownResolutionHint"),
            },
        );
        emit(
            request,
            Update::ForceAvailable(plugin_flag(l, force_vis::FLAG)),
        );
        emit(request, Update::PartyAvailable(party::available(l)));
        emit(request, Update::RoduxEnabled(allowed && rodux::enabled(l)));
        return emit(request, Update::Internal(allowed));
    }
    if matches!(
        op,
        Request::Rodux(renium_ipc::emulation::Rodux::Observe(true))
    ) && !rodux::enabled(l)
    {
        return;
    }
    let mut update = None;
    if let Err(e) = run(l, |t| {
        let s = S(t);
        if !internal(s) {
            raise(s, "Internal permission required");
        }
        update = match &op {
            Request::Storybook(action) => storybook::apply(s, request, action),
            _ => apply(s, &op),
        };
    }) {
        if matches!(op, Request::Storybook(_)) {
            return emit(request, Update::Storybook(Err(e)));
        }
        if matches!(
            op,
            Request::RobloxEvent(_)
                | Request::Memory { .. }
                | Request::Inspector(_)
                | Request::Rodux(_)
        ) {
            return fail(request, &e);
        }
        if matches!(op, Request::Start { playback: true, .. }) {
            let _ = run(l, |t| visualizer::unmount(S(t)));
        }
        update = Some(Update::Error(e));
    }
    if let Some(update) = update {
        emit(request, update);
    }
}

fn apply(s: S, op: &Request) -> Option<Update> {
    match op {
        Request::Access
        | Request::Storybook(_)
        | Request::Party(_)
        | Request::PublishFlags
        | Request::PlayerSettings { .. }
        | Request::CameraModel(_)
        | Request::CameraSpeed { .. }
        | Request::ForceProperty(_)
        | Request::WatchPlayer(_)
        | Request::DeviceEmulator(_) => unreachable!(),
        Request::Inspector(action) => {
            inspector::apply(s, action);
            None
        }
        Request::Rodux(action) => {
            rodux::send_call(s, *action);
            None
        }
        Request::RobloxEvent(parameters) => {
            s.method(
                s.service(c"VirtualInputManager"),
                c"sendRobloxEvent",
                0,
                |s| {
                    for value in parameters {
                        s.str(value);
                    }
                    3
                },
            );
            None
        }
        Request::Memory { key, value } => {
            let storage = s.service(c"MemStorageService");
            if let Some(value) = value {
                s.method(storage, c"SetItem", 0, |s| {
                    s.str(key);
                    s.str(value);
                    2
                });
                s.global(c"print");
                s.str("This operation was successful!");
                unsafe { (api().call)(s.0, 1, 0) };
            } else {
                // MemStorageEventView discards the return, preserving the Value editor.
                s.method(storage, c"GetItem", 0, |s| {
                    s.str(key);
                    1
                });
            }
            None
        }
        Request::WatchDevice(enabled) => {
            if *enabled {
                // The recording tab replaces the file selector and its playback payload.
                SELECTED.lock().unwrap().take();
            }
            watch_device(s, *enabled);
            enabled.then(|| Update::Device(device(s)))
        }
        Request::List => {
            let list = s.method(folder(s), c"GetChildren", 1, |_| 0);
            let mut names = Vec::new();
            for i in 1..=unsafe { (api().objlen)(s.0, list) } {
                unsafe { (api().rawgeti)(s.0, list, i) };
                let child = s.top();
                if s.text(s.field(child, c"ClassName")).as_deref() == Some("StringValue") {
                    names.push(s.text(s.field(child, c"Name")).unwrap_or_default());
                }
                s.truncate(list);
            }
            Some(Update::Files(names))
        }
        Request::Load(name) => {
            SELECTED.lock().unwrap().take();
            let child = find(s, folder(s), name);
            if s.kind(child) == T_NIL
                || s.text(s.field(child, c"ClassName")).as_deref() != Some("StringValue")
            {
                raise(s, "Recording not found");
            }
            let json = s.text(s.field(child, c"Value")).unwrap_or_default();
            let info = match recording(name, &json) {
                Ok(info) => info,
                Err(e) => return Some(Update::Error(e)),
            };
            *SELECTED.lock().unwrap() = Some(json.into());
            Some(info)
        }
        Request::Save(name) => {
            let Some(name) = name else {
                CAPTURE.lock().unwrap().take();
                return None;
            };
            let parent = folder(s);
            let child = new_instance(s, "StringValue");
            let json = CAPTURE.lock().unwrap().take()?;
            s.str(&json);
            s.set(child, c"Value");
            s.call_global(c"os", c"date", 1, |s| {
                s.str("%x %X");
                1
            });
            s.set(child, c"Name");
            s.dup(parent);
            s.set(child, c"Parent");
            if !name.is_empty() {
                s.str(name);
                s.set(child, c"Name");
            }
            None
        }
        Request::Start {
            playback,
            device: emulate,
            filters,
        } => {
            if play_role(s.0) != Some(PlayRole::Client) {
                raise(s, "User Input Playback requires a play client");
            }
            let game = s.global(c"game");
            let loaded = s.method(game, c"IsLoaded", 1, |_| 0);
            if unsafe { (api().toboolean)(s.0, loaded) } == 0 {
                once(s, game, c"Loaded", ready);
                return None;
            }
            let players = s.service(c"Players");
            if s.kind(s.field(players, c"LocalPlayer")) == T_NIL {
                once(s, players, c"PlayerAdded", ready);
                return None;
            }
            s.truncate(0);
            if let Some(d) = emulate {
                set_device(s, d);
                s.truncate(0);
            }
            let manager = s.service(c"VirtualInputManager");
            if !playback {
                s.method(manager, c"StopRecording", 0, |_| 0);
                let metadata = device(s);
                s.truncate(manager);
                s.str(&serde_json::to_string(&metadata).unwrap());
                s.set(REGISTRY, c"renium.recordingDevice");
            }
            filter(s, manager, *filters);
            if *playback {
                let Some(json) = SELECTED.lock().unwrap().clone() else {
                    return Some(Update::Error("Recording data string not found".into()));
                };
                emit(0, Update::Playing);
                visualizer::mount(s, manager);
                s.method(manager, c"StartPlayingJSON", 0, |s| {
                    s.str(&json);
                    1
                });
                None
            } else {
                s.method(manager, c"StartRecording", 0, |_| 0);
                Some(Update::Recording)
            }
        }
        Request::Stop { playback } => {
            if play_role(s.0) != Some(PlayRole::Client) {
                raise(s, "User Input Playback requires a play client");
            }
            let manager = s.service(c"VirtualInputManager");
            if *playback {
                s.method(manager, c"StopPlaying", 0, |_| 0);
            } else {
                once(s, manager, c"RecordingCompleted", recorded);
                s.method(manager, c"StopRecording", 0, |_| 0);
            }
            None
        }
    }
}

fn recording(name: &str, json: &str) -> Result<Update, String> {
    #[derive(Deserialize)]
    struct Recording {
        #[serde(rename = "additionalMetadata")]
        device: Device,
        duration: f64,
        events: Vec<serde::de::IgnoredAny>,
    }
    let data: Recording = serde_json::from_str(json).map_err(|e| e.to_string())?;
    if data.duration < 0. {
        return Err("recording duration cannot be negative".into());
    }
    Ok(Update::Loaded {
        name: name.into(),
        device: data.device,
        seconds: data.duration / 1000.,
        events: data.events.len(),
    })
}

fn find(s: S, parent: c_int, name: &str) -> c_int {
    s.method(parent, c"FindFirstChild", 1, |s| {
        s.str(name);
        1
    })
}

fn new_instance(s: S, class: &str) -> c_int {
    s.call_global(c"Instance", c"new", 1, |s| {
        s.str(class);
        1
    })
}

fn folder(s: S) -> c_int {
    const NAME: &str = "User Input Recordings";
    let parent = s.service(c"ReplicatedStorage");
    let existing = find(s, parent, NAME);
    if s.kind(existing) != T_NIL {
        if s.text(s.field(existing, c"ClassName")).as_deref() != Some("Folder") {
            raise(
                s,
                "ReplicatedStorage.User Input Recordings must be a folder!",
            );
        }
        return existing;
    }
    let folder = new_instance(s, "Folder");
    s.str(NAME);
    s.set(folder, c"Name");
    s.dup(parent);
    s.set(folder, c"Parent");
    folder
}

pub(super) fn disconnect(s: S, slots: &[&CStr]) {
    for slot in slots {
        let old = s.field(REGISTRY, slot);
        if s.kind(old) != T_NIL {
            s.method(old, c"Disconnect", 0, |_| 0);
            unsafe { (api().pushnil)(s.0) };
            s.set(REGISTRY, slot);
        }
        s.pop(1);
    }
}

fn watch_property(s: S, owner: c_int, property: &str, callback: CFn) {
    let signal = s.method(owner, c"GetPropertyChangedSignal", 1, |s| {
        s.str(property);
        1
    });
    connect_signal(s, signal, callback);
}

// PlayerEmulator watches seven properties on the same service.
// Forward just the field that changed so unrelated profile edits are preserved.
unsafe extern "C-unwind" fn player_changed(l: L) -> c_int {
    use renium_ipc::emulation::PlayerChange::*;
    let s = S(l);
    let player = s.service(c"PlayerEmulatorService");
    let boolean = |key| unsafe { (api().toboolean)(l, s.field(player, key)) != 0 };
    let string = |key| s.text(s.field(player, key)).unwrap_or_default();
    let change = match s.text(1).as_deref() {
        Some("PlayerEmulationEnabled") => Enabled(boolean(c"PlayerEmulationEnabled")),
        Some("PrerollAdEnabled") => Preroll(boolean(c"PrerollAdEnabled")),
        Some("EmulatedCountryCode") => Region(string(c"EmulatedCountryCode")),
        Some("EmulatedGameLocale") => Locale(string(c"EmulatedGameLocale")),
        Some("PseudolocalizationEnabled") => Pseudo(boolean(c"PseudolocalizationEnabled")),
        Some("TextElongationFactor") => {
            Elongate(s.number(s.field(player, c"TextElongationFactor")) as u8)
        }
        Some("CustomPoliciesEnabled") => Custom(boolean(c"CustomPoliciesEnabled")),
        _ => return 0,
    };
    emit(0, Update::Player(change));
    0
}

unsafe extern "C-unwind" fn device_changed(l: L) -> c_int {
    emit(0, Update::Device(device(S(l))));
    0
}

// DMBridge #18–22. Rebinding after play replaces all three edit VM connections.
fn watch_device(s: S, enabled: bool) {
    const SLOTS: [&CStr; 3] = [
        c"renium.playbackId",
        c"renium.playbackOrientation",
        c"renium.playbackViewport",
    ];
    disconnect(s, &SLOTS);
    s.truncate(0);
    if enabled {
        let service = s.service(c"StudioDeviceEmulatorService");
        connect(s, service, c"CurrentDeviceIdChanged", device_changed);
        s.set(REGISTRY, SLOTS[0]);
        connect(s, service, c"OrientationChanged", device_changed);
        s.set(REGISTRY, SLOTS[1]);
        let camera = s.field(s.global(c"workspace"), c"CurrentCamera");
        watch_property(s, camera, "ViewportSize", device_changed);
        s.set(REGISTRY, SLOTS[2]);
        s.truncate(0);
    }
}

fn device(s: S) -> Device {
    let service = s.service(c"StudioDeviceEmulatorService");
    let id = s.method(service, c"GetCurrentDeviceId", 1, |_| 0);
    let orientation = s.method(service, c"GetCurrentOrientation", 1, |_| 0);
    let camera = s.field(s.global(c"workspace"), c"CurrentCamera");
    let size = s.field(camera, c"ViewportSize");
    Device {
        device_id: s.text(id).unwrap_or_default(),
        orientation: s.text(s.field(orientation, c"Name")).unwrap_or_default(),
        resolution: [c"X", c"Y"].map(|axis| s.number(s.field(size, axis)) as u32),
    }
}

fn set_device(s: S, d: &Device) {
    let service = s.service(c"StudioDeviceEmulatorService");
    if d.device_id == "default" {
        let resolution = s.call_global(c"Vector2", c"new", 1, |s| {
            for n in d.resolution {
                s.num(n as f64);
            }
            2
        });
        s.method(service, c"EmulatePCDeviceWithResolution", 0, |s| {
            s.str("Test Computer Device");
            s.dup(resolution);
            2
        });
    } else {
        s.method(service, c"SetCurrentDeviceId", 0, |s| {
            s.str(&d.device_id);
            1
        });
        s.method(service, c"SetCurrentOrientation", 0, |s| {
            s.str(&d.orientation);
            1
        });
    }
}

fn filter(s: S, manager: c_int, enabled: [bool; 5]) {
    const TYPES: [&[&CStr]; 5] = [
        &[c"MouseMovement"],
        &[c"MouseButton1", c"MouseButton2", c"MouseButton3"],
        &[c"Keyboard"],
        &[
            c"Gamepad1",
            c"Gamepad2",
            c"Gamepad3",
            c"Gamepad4",
            c"Gamepad5",
            c"Gamepad6",
            c"Gamepad7",
            c"Gamepad8",
        ],
        &[c"Touch"],
    ];
    let types = s.field(s.global(c"Enum"), c"UserInputType");
    s.method(manager, c"SetInputTypesToIgnore", 0, |s| {
        unsafe { (api().createtable)(s.0, 0, 0) };
        let list = s.top();
        let mut i = 0;
        for (group, on) in TYPES.into_iter().zip(enabled) {
            if !on {
                for key in group {
                    i += 1;
                    s.int(i);
                    s.field(types, key);
                    unsafe { (api().rawset)(s.0, list) };
                }
            }
        }
        1
    });
    s.truncate(manager);
}

fn once(s: S, owner: c_int, signal: &CStr, callback: CFn) {
    s.method(s.field(owner, signal), c"Once", 0, |s| {
        unsafe { (api().pushcclosurek)(s.0, callback, c"emulation".as_ptr(), 0, std::ptr::null()) };
        1
    });
}

unsafe extern "C-unwind" fn ready(_: L) -> c_int {
    emit(0, Update::Ready);
    0
}

unsafe extern "C-unwind" fn ended(l: L) -> c_int {
    visualizer::unmount(S(l));
    emit(0, Update::Ended);
    0
}

unsafe extern "C-unwind" fn recorded(l: L) -> c_int {
    let s = S(l);
    let capture = || -> Option<String> {
        let mut json: serde_json::Value = serde_json::from_str(&s.text(1)?).ok()?;
        let data = json.as_object_mut()?;
        let device = s.text(s.field(REGISTRY, c"renium.recordingDevice"))?;
        data.insert(
            "additionalMetadata".into(),
            serde_json::from_str(&device).ok()?,
        );
        data.entry("additionalLuaState")
            .or_insert_with(|| serde_json::json!(["dummy state"]));
        Some(json.to_string())
    };
    if let Some(json) = capture() {
        let bytes = json.len();
        *CAPTURE.lock().unwrap() = Some(json);
        emit(0, Update::Recorded(bytes));
    } else {
        emit(0, Update::Error("Invalid recording data".into()));
    }
    0
}
