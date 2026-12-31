//! AudioSourceTracker and DMCoordinator. Only the focused DataModel owns a
//! subscription. Index its sources once, then sample them on engine heartbeats.
use super::*;

mod billboard;
mod ground;
mod input;
mod meter;
mod rolloff;

use avatar::{find, named, parent};
pub(in crate::luau) use input::{deselect_audio, scrollable_at};
use renium_ipc::{AudioBillboards, AudioMember, AudioVariant, InstanceId};

const ROOT: &str = "AudioViewportVisualizations";

fn folder(s: S, owner: c_int, name: &str) -> c_int {
    let item = named(s, "Folder", name);
    unsafe { (api().pushboolean)(s.0, 0) };
    s.set(item, c"Archivable");
    parent(s, item, owner);
    item
}

pub(super) fn root_folder(s: S, name: &str) -> c_int {
    let gui = s.service(c"CoreGui");
    let existing = find(s, gui, name);
    if is(s, existing, "Folder") {
        existing
    } else {
        folder(s, gui, name)
    }
}

pub(super) fn remove_empty_root(s: S, root: c_int) {
    if s.kind(root) != T_NIL {
        let children = s.method(root, c"GetChildren", 1, |_| 0);
        if unsafe { (api().objlen)(s.0, children) } == 0 {
            s.method(root, c"Destroy", 0, |_| 0);
        }
        s.pop(1);
    }
}

// ContainersUtil shares the non-archivable root between the overlay's groups.
fn create_group(s: S, state: c_int, key: &CStr, name: &str) -> c_int {
    unsafe { (api().createtable)(s.0, 0, 3) };
    let group = s.top();
    let root = root_folder(s, ROOT);
    folder(s, root, name);
    s.set(group, c"folder");
    s.truncate(group);
    s.dup(group);
    s.set(state, key);
    group
}

fn clear_group(s: S, state: c_int, key: &CStr) {
    let group = s.field(state, key);
    if s.kind(group) != T_NIL {
        let folder = s.field(group, c"folder");
        let root = s.field(folder, c"Parent");
        s.method(folder, c"Destroy", 0, |_| 0);
        remove_empty_root(s, root);
        unsafe { (api().pushnil)(s.0) };
        s.set(state, key);
    }
    s.truncate(state);
}

const STATE: &CStr = c"renium.audioViewport";
// AudioSourceTracker keeps this setting across close/open in the same VM.
const ACTIVE_ONLY: &CStr = c"renium.audioViewport.activeOnly";
const SIGNALS: [&CStr; 3] = [c"DescendantAdded", c"DescendantRemoving", c"Heartbeat"];

#[derive(Default)]
struct Scratch {
    audio: AudioBillboards,
    by_source: HashMap<InstanceId, (bool, Option<u32>)>,
    projected: usize,
}

#[derive(Default)]
struct Snapshot {
    vm: usize,
    last: ViewportInfo,
    scratch: Scratch,
}

static SNAPSHOT: std::sync::LazyLock<Mutex<Snapshot>> = std::sync::LazyLock::new(Mutex::default);

fn close(s: S, state: c_int) {
    rolloff::clear(s, state);
    meter::close(s, state);
    unsafe { (api().pushnil)(s.0) };
    s.set(REGISTRY, STATE);
    for signal in SIGNALS.into_iter().chain(input::SIGNALS) {
        let connection = s.field(state, signal);
        if s.kind(connection) != T_NIL {
            s.method(connection, c"Disconnect", 0, |_| 0);
        }
        s.truncate(state);
    }
    let mut snapshot = SNAPSHOT.lock().unwrap();
    if snapshot.vm == global_of(s.0) {
        *snapshot = Snapshot::default();
    }
}

fn insert(s: S, map: c_int, item: c_int, meters: bool) {
    s.dup(item);
    if meters {
        unsafe { (api().createtable)(s.0, 0, 0) };
    } else {
        s.dup(item);
    }
    unsafe { (api().rawset)(s.0, map) };
}

fn descendant(l: L, present: bool) -> c_int {
    let s = S(l);
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) != T_NIL
        && matches!(
            bytes(s, s.field(1, c"ClassName")),
            b"AudioEmitter" | b"Sound"
        )
    {
        let sources = s.field(state, c"sources");
        if !present {
            meter::remove(s, sources, 1);
        } else if !contains(s, sources, 1) {
            insert(s, sources, 1, true);
        }
    }
    0
}

unsafe extern "C-unwind" fn added(l: L) -> c_int {
    descendant(l, true)
}

unsafe extern "C-unwind" fn removed(l: L) -> c_int {
    descendant(l, false)
}

fn index(s: S, all: c_int, meters: bool) {
    let count = unsafe { (api().objlen)(s.0, all) };
    unsafe { (api().createtable)(s.0, 0, count) };
    let sources = s.top();
    for i in 1..=count {
        unsafe { (api().rawgeti)(s.0, all, i) };
        insert(s, sources, s.top(), meters);
        s.pop(1);
    }
}

fn open(s: S) -> c_int {
    unsafe { (api().createtable)(s.0, 0, 8) };
    let state = s.top();
    let game = s.global(c"game");
    let run = s.service(c"RunService");
    let all = s.method(game, c"QueryDescendants", 1, |s| {
        s.str("Sound, AudioEmitter");
        1
    });
    index(s, all, true);
    s.set(state, c"sources");
    s.truncate(run);
    meter::open(s, state);
    billboard::Camera::open(s, state);
    unsafe {
        (api().pushcclosurek)(
            s.0,
            studio_color,
            c"studioColor".as_ptr(),
            0,
            std::ptr::null(),
        )
    };
    s.set(state, c"color");
    define_flag(s.0, "RenderGroundRings");
    for (key, name) in [
        (c"positionType", "EmitterListenerPositionTypeEnabled"),
        (c"groundRings", "RenderGroundRings"),
        (c"doubleSided", "HandleAdornmentDoubleSided"),
    ] {
        let enabled = emulation::flag(s.0, c"GetFastFlag", name);
        unsafe { (api().pushboolean)(s.0, enabled.into()) };
        s.set(state, key);
    }
    s.dup(state);
    s.set(REGISTRY, STATE);
    for (signal, (owner, callback)) in
        SIGNALS
            .into_iter()
            .zip([(game, added as CFn), (game, removed), (run, heartbeat)])
    {
        connect(s, owner, signal, callback);
        s.set(state, signal);
        s.truncate(run);
    }
    if play_role(s.0) == Some(renium_ipc::PlayRole::Client) {
        input::listen(s, state);
    }
    s.truncate(state);
    state
}

// SoundEmitterUtil.getDistanceAttenuationRange uses the curve's distance keys,
// not the gain values or DistanceAttenuationBounds, in Custom mode.
fn emitter_range(s: S, item: c_int) -> (f32, f32) {
    let mode = s.field(item, c"DistanceAttenuationMode");
    if bytes(s, s.field(mode, c"Name")) != b"Custom" {
        let bounds = s.field(item, c"DistanceAttenuationBounds");
        return (
            s.number(s.field(bounds, c"Min")) as f32,
            s.number(s.field(bounds, c"Max")) as f32,
        );
    }
    let curve = s.method(item, c"GetDistanceAttenuation", 1, |_| 0);
    let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
    unsafe { (api().pushnil)(s.0) };
    while unsafe { (api().next)(s.0, curve) } != 0 {
        let distance = s.number(curve + 1);
        min = min.min(distance);
        max = max.max(distance);
        s.pop(1);
    }
    if min == f64::INFINITY {
        let game = s.global(c"game");
        let setting = |name| {
            let value = s.number(s.method(game, c"GetFastInt", 1, |s| {
                s.str(name);
                1
            }));
            s.pop(1);
            value
        };
        min = setting("AudioEmitterPannerMinDistanceNumerator")
            / setting("AudioEmitterPannerMinDistanceDenominator").max(1.);
        max = setting("AudioEmitterPannerMaxDistance");
    }
    (min as f32, max as f32)
}

fn contains(s: S, items: c_int, item: c_int) -> bool {
    s.dup(item);
    unsafe { (api().rawget)(s.0, items) };
    let found = s.kind(-1) != T_NIL;
    s.pop(1);
    found
}

fn emission_source(s: S, item: c_int, parent: c_int, emitter: bool, position_type: bool) -> c_int {
    if emitter && position_type {
        let linked = bytes(s, s.field(s.field(item, c"PositionType"), c"Name")) == b"Instance";
        s.pop(2);
        if linked {
            let target = s.field(item, c"PositionInstance");
            if s.kind(target) != T_NIL {
                return target;
            }
            s.pop(1);
        }
    }
    parent
}

// CameraFramingUtil.targetBounds. A model's pivot can be outside its bounding box.
fn frame_target(s: S, item: c_int, position_type: bool) -> Option<([f32; 12], [f32; 3])> {
    let emitter = is(s, item, "AudioEmitter");
    let sound = is(s, item, "Sound");
    let target = if emitter || sound {
        emission_source(s, item, s.field(item, c"Parent"), emitter, position_type)
    } else {
        item
    };
    if is(s, target, "BasePart") {
        return Some((
            read_cframe(s, s.field(target, c"CFrame")),
            vector(s, s.field(target, c"Size")),
        ));
    }
    let frame = if is(s, target, "Attachment") {
        s.field(target, c"WorldCFrame")
    } else if sound {
        return None;
    } else if is(s, target, "Model") {
        let cf = s.method(target, c"GetBoundingBox", 2, |_| 0) - 1;
        let mut frame = read_cframe(s, cf);
        let mut size = vector(s, cf + 1);
        let pivot = s.field(s.method(target, c"GetPivot", 1, |_| 0), c"Position");
        let local = vector(
            s,
            s.method(cf, c"PointToObjectSpace", 1, |s| {
                s.dup(pivot);
                1
            }),
        );
        for i in 0..3 {
            let half = size[i] * 0.5;
            let (lo, hi) = (local[i].min(-half), local[i].max(half));
            size[i] = hi - lo;
            for j in 0..3 {
                frame[j] += frame[3 + j * 3 + i] * ((lo + hi) * 0.5);
            }
        }
        return Some((frame, size));
    } else if is(s, target, "Camera") {
        s.field(target, c"CFrame")
    } else if is(s, target, "PVInstance") {
        s.method(target, c"GetPivot", 1, |_| 0)
    } else {
        return None;
    };
    Some((read_cframe(s, frame), [4.; 3]))
}

pub(in crate::luau) fn frame_audio(l: L) -> Result<(), String> {
    run(l, |t| {
        let s = S(t);
        let state = s.field(REGISTRY, STATE);
        if s.kind(state) == T_NIL {
            return;
        }
        let position_type = flag(s, state, c"positionType");
        s.truncate(0);
        let selection = s.method(s.service(c"Selection"), c"Get", 1, |_| 0);
        let mut boxes = Vec::new();
        avatar::each(s, selection, |item| {
            boxes.extend(frame_target(s, item, position_type))
        });
        // bounds preserves a single oriented box and unions the world extents of multiple boxes.
        let Some((frame, size)) = bounds(&boxes) else {
            return;
        };
        s.truncate(0);
        let camera = s.field(s.global(c"workspace"), c"CurrentCamera");
        if s.kind(camera) != T_NIL {
            let objs = s.field(REGISTRY, c"renium.objs");
            let cf = push_with(s, objs, &Value::CFrame(frame));
            let sz = push_with(s, objs, &Value::Vector3(size));
            s.method(camera, c"ZoomToExtents", 0, |s| {
                s.dup(cf);
                s.dup(sz);
                2
            });
        }
    })
}

fn vector(s: S, idx: c_int) -> [f32; 3] {
    read_vec3(s, idx, [c"X", c"Y", c"Z"])
}

// StudioColorsUtil reads each preference independently under pcall.
unsafe extern "C-unwind" fn studio_color(l: L) -> c_int {
    let s = S(l);
    let key = if s.number(1) == 0. {
        c"Select Color"
    } else {
        c"Hover Over Color"
    };
    let color = s.field(s.field(settings(s, c"settings"), c"Studio"), key);
    for channel in [c"R", c"G", c"B"] {
        s.field(color, channel);
    }
    3
}

fn colors(s: S, state: c_int) -> [[f32; 3]; 2] {
    std::array::from_fn(|i| {
        s.global(c"pcall");
        s.field(state, c"color");
        s.int(i as i64);
        unsafe { (api().call)(s.0, 2, 4) };
        let rgb = if unsafe { (api().toboolean)(s.0, -4) } != 0 {
            [-3, -2, -1].map(|idx| s.number(idx) as f32)
        } else {
            [[25., 153., 255.], [178., 229., 255.]][i].map(|v| v / 255.)
        };
        s.pop(4);
        rgb
    })
}

fn sample(
    s: S,
    state: c_int,
    scratch: &mut Scratch,
    names: &mut Vec<(InstanceId, String)>,
) -> Option<u32> {
    let Scratch {
        audio,
        by_source,
        projected,
    } = scratch;
    audio.members.clear();
    audio.icons.clear();
    // At most N-1 links of 32 px. Even in a straight chain the centroid
    // moves a representative by at most half that span.
    let max_offset = projected.saturating_sub(1) as f32 * 16.;
    let sources = s.field(state, c"sources");
    let selection = s.field(state, c"selection");
    let active_only = flag(s, REGISTRY, ACTIVE_ONLY);
    let position_type = flag(s, state, c"positionType");
    let camera = billboard::Camera::current(s, state);
    let mut solo = None;
    let mut count = 0;
    unsafe { (api().pushnil)(s.0) };
    let key = s.top();
    loop {
        s.truncate(key);
        if unsafe { (api().next)(s.0, sources) } == 0 {
            break;
        }
        let item = key;
        let meter = s.top();
        let emitter = is(s, item, "AudioEmitter");
        let level = meter::level(s, state, item, meter, emitter);
        if active_only && level.is_none() {
            meter::hide(s, meter);
            continue;
        }
        s.truncate(meter);
        let parent = s.field(item, c"Parent");
        // refreshSelection considers the selected objects and their direct children.
        let selected = contains(s, selection, item) || contains(s, selection, parent);
        let source = emission_source(s, item, parent, emitter, position_type);
        if !(is(s, source, "BasePart")
            || is(s, source, "Attachment")
            || emitter && is(s, source, "Model"))
        {
            meter::hide(s, meter);
            continue;
        }
        let pose = s.method(item, c"GetWorldCFrame", 1, |_| 0);
        if s.kind(pose) == T_NIL {
            meter::hide(s, meter);
            continue;
        }
        let position = s.field(pose, c"Position");
        // BillboardManager.updateBillboards projects the first member and tests
        // occlusion once per emitting object, even for a stack of sounds.
        let id = id_of(s, source);
        let (seen, slot) = by_source.entry(id).or_default();
        if !*seen {
            *seen = true;
            let extra = if slot.is_some() { max_offset } else { 0. };
            *slot = camera.as_ref().and_then(|cam| {
                let data = cam.project(s, source, position, id, selected, extra)?;
                let index = audio.icons.len() as u32;
                audio.icons.push(data);
                Some(index)
            });
        }
        let icon = *slot;
        if selected {
            count += 1;
            if count == 1 {
                let center = vector(s, position);
                s.truncate(parent);
                let (inner, outer) = if emitter {
                    emitter_range(s, item)
                } else {
                    (
                        s.number(s.field(item, c"RollOffMinDistance")) as f32,
                        s.number(s.field(item, c"RollOffMaxDistance")) as f32,
                    )
                };
                solo = Some((center, [outer, inner]));
            }
        }
        s.truncate(meter);
        let id = id_of(s, item);
        let variant = match level.filter(|_| icon.is_some()) {
            None => AudioVariant::Standard,
            Some(v) if v <= 0.7 => AudioVariant::Success,
            Some(v) if v < 1. => AudioVariant::Warning,
            Some(_) => AudioVariant::Alert,
        };
        audio.members.push(AudioMember {
            item: id,
            icon,
            variant,
            selected,
        });
        // Keep the interned Luau string. Camera motion and meter changes
        // don't need another name allocation or a copy over IPC.
        let old = s.field(meter, c"name");
        let name = s.field(item, c"Name");
        if s.kind(old) == T_NIL || bytes(s, old) != bytes(s, name) {
            names.push((id, String::from_utf8_lossy(bytes(s, name)).into_owned()));
            s.set(meter, c"name");
        }
    }
    by_source.retain(|_, (seen, _)| std::mem::take(seen));
    *projected = audio.icons.len();
    s.truncate(state);
    (audio.viewport, audio.pointer) = match camera {
        Some(cam) if !audio.icons.is_empty() => (cam.size, cam.pointer(s)),
        _ => Default::default(),
    };
    audio.colors = if audio.icons.is_empty() && count != 1 {
        Default::default()
    } else {
        colors(s, state)
    };
    if let Some((center, radii)) = solo.filter(|_| count == 1) {
        Some(rolloff::update(s, state, center, audio.colors[0], radii))
    } else {
        rolloff::clear(s, state);
        None
    }
}

pub(super) fn sync(s: S, enabled: bool, inactive: bool, info: &mut ViewportInfo) {
    let mut state = s.field(REGISTRY, STATE);
    if !enabled {
        if s.kind(state) != T_NIL {
            close(s, state);
        }
        return;
    }
    if s.kind(state) == T_NIL {
        s.pop(1);
        state = open(s);
    }
    let was_active_only = flag(s, REGISTRY, ACTIVE_ONLY);
    unsafe { (api().pushboolean)(s.0, (!inactive).into()) };
    s.set(REGISTRY, ACTIVE_ONLY);
    let items = s.method(s.service(c"Selection"), c"Get", 1, |_| 0);
    let items = if !inactive && !was_active_only {
        meter::filter_selection(s, state, items)
    } else {
        items
    };
    index(s, items, false);
    s.set(state, c"selection");
    s.truncate(0);
    let mut scratch = std::mem::take(&mut SNAPSHOT.lock().unwrap().scratch);
    info.rolloff_revision = sample(
        s,
        s.field(REGISTRY, STATE),
        &mut scratch,
        &mut info.audio_names,
    );
    info.audio = scratch.audio.clone();
    let mut snapshot = SNAPSHOT.lock().unwrap();
    snapshot.vm = global_of(s.0);
    snapshot.last.rolloff_revision = info.rolloff_revision;
    std::mem::swap(&mut snapshot.last.audio, &mut scratch.audio);
    snapshot.scratch = scratch;
}

unsafe extern "C-unwind" fn heartbeat(l: L) -> c_int {
    let s = S(l);
    s.truncate(0);
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) == T_NIL {
        return 0;
    }
    if !tracked(l) {
        close(s, state);
        return 0;
    }

    // Never hold a Rust lock across engine calls. Publish geometry changes only.
    let mut scratch = std::mem::take(&mut SNAPSHOT.lock().unwrap().scratch);
    let mut names = Vec::new();
    let revision = sample(s, state, &mut scratch, &mut names);
    let mut snapshot = SNAPSHOT.lock().unwrap();
    let update = (snapshot.vm == global_of(l)
        && (!names.is_empty()
            || snapshot.last.audio != scratch.audio
            || snapshot.last.rolloff_revision != revision))
        .then(|| {
            std::mem::swap(&mut snapshot.last.audio, &mut scratch.audio);
            snapshot.last.rolloff_revision = revision;
            Box::new(ViewportInfo {
                audio_names: names,
                ..snapshot.last.clone()
            })
        });
    snapshot.scratch = scratch;
    drop(snapshot);
    if let Some(info) = update {
        send(0, renium_ipc::Message::ViewportInfo(info));
    }
    0
}
