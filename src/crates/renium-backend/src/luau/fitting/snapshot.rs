//! PreviewViewportFrame. One interactive frame and one static readback per editor.
//! Fold edits during readback into a single new frame, never an idle loop.
use super::*;

const THUMB: &CStr = c"renium.fitting.thumbnail";
const PRELOAD_MS: u64 = 2_000;
const PRELOADED: i64 = -2;

pub(super) fn close_thumbnail(s: S) {
    let thumb = s.field(REGISTRY, THUMB);
    if s.kind(thumb) == T_TABLE {
        unsafe { (api().pushnil)(s.0) };
        s.set(REGISTRY, THUMB);
        let screen = s.field(thumb, c"screen");
        if s.kind(screen) != T_NIL {
            s.method(screen, c"Destroy", 0, |_| 0);
        }
    }
    s.truncate(thumb - 1);
}

pub(super) fn thumbnail(s: S, id: u64, wheel: bool) {
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) != T_TABLE {
        return;
    }
    unsafe { (api().createtable)(s.0, 0, 4) };
    let thumb = s.top();
    s.field(state, c"request");
    s.set(thumb, c"request");
    s.int(id as i64);
    s.set(thumb, c"id");
    push_with(s, 0, &Value::Bool(wheel));
    s.set(thumb, c"wheel");
    s.set(REGISTRY, THUMB);
    let entry = if id == 0 {
        s.field(state, c"handle")
    } else {
        preview::asset(s, state, id)
    };
    if s.kind(entry) == T_TABLE {
        bundle::load(s, state, entry);
    } else {
        thumbnail_ready(s, state, id, (s.kind(entry) == T_USERDATA).then_some(entry));
    }
}

// PreviewAvatarWheel clones a dressed model. StaticLCAssetRenderModel
// strips BaseWrap only for the undressed, custom catalog item.
pub(super) fn thumbnail_ready(s: S, state: c_int, id: u64, entry: Option<c_int>) {
    let thumb = s.field(REGISTRY, THUMB);
    if s.kind(thumb) != T_TABLE || s.number(s.field(thumb, c"id")) as u64 != id {
        return;
    }
    let Some(entry) = entry else {
        let request = s.number(s.field(thumb, c"request")) as u64;
        close_thumbnail(s);
        send(
            request,
            Message::AccessoryFitState(Update::Thumbnail([0; 2], Vec::new())),
        );
        return;
    };
    let wheel = unsafe { (api().toboolean)(s.0, s.field(thumb, c"wheel")) } != 0;
    let copy = if wheel {
        dress(s, state, entry)
    } else {
        s.method(entry, c"Clone", 1, |_| 0)
    };
    let side = if wheel { 48 } else { 120 };
    let viewport = surface(s, side, side);
    scene(s, thumb, copy, viewport, !wheel);
    s.truncate(viewport);
    let world = find(s, viewport, "WorldModel");
    let size = s.method(world, c"GetBoundingBox", 2, |_| 0);
    let at = vector(s, size - 1, c"Position");
    let scale = s.number(s.field(thumb, c"distance")) as f32 / 1.5_f32.sqrt();
    let eye = std::array::from_fn(|i| at[i] + [-0.5, 0.5, -1.][i] * scale);
    let camera = s.field(viewport, c"CurrentCamera");
    look_at(s, eye, at);
    s.set(camera, c"CFrame");
    s.field(s.field(camera, c"CFrame"), c"LookVector");
    s.set(viewport, c"LightDirection");
    capture::<false, true>(s, thumb, viewport);
}

pub(super) fn configure(
    s: S,
    [width, height]: [u16; 2],
    camera: Option<[f32; 12]>,
    animation: u64,
    playhead: f32,
) {
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) != T_TABLE {
        return;
    }
    let mut rebuild = false;
    for (key, value) in [
        (c"width", width as f64),
        (c"height", height as f64),
        (c"animation", animation as f64),
        (c"playhead", playhead.into()),
    ] {
        if s.number(s.field(state, key)) != value {
            rebuild |= key == c"width" || key == c"height" || key == c"animation";
            s.num(value);
            s.set(state, key);
        }
        s.truncate(state);
    }
    if let Some(frame) = camera {
        push_with(s, 0, &Value::CFrame(frame));
    } else {
        unsafe { (api().pushnil)(s.0) };
    }
    s.set(state, c"view");
    request_frame(s, state, rebuild);
}

fn dress(s: S, state: c_int, source: c_int) -> c_int {
    let body = s.method(source, c"Clone", 1, |_| 0);
    let identity = translation(s, [0.; 3]);
    s.method(body, c"PivotTo", 0, |s| {
        s.dup(identity);
        1
    });
    s.truncate(body);
    let handle = s.method(s.field(state, c"handle"), c"Clone", 1, |_| 0);
    let mount = name(s, s.field(state, c"mount"));
    s.truncate(handle);
    let target = s.method(body, c"FindFirstChild", 1, |s| {
        s.str(&mount);
        unsafe { (api().pushboolean)(s.0, 1) };
        2
    });
    if is_a(s, target, "Attachment") {
        attach(s, state, handle, body, target, false);
    } else {
        // A custom cage mannequin only has BodyFrontAttachment.
        let pivot = s.method(s.field(state, c"model"), c"GetPivot", 1, |_| 0);
        s.method(pivot, c"ToObjectSpace", 1, |s| {
            s.field(handle, c"CFrame");
            1
        });
        s.set(handle, c"CFrame");
    }
    parent(s, handle, body);
    s.truncate(target);
    layers::dress(s, state, body, handle, target);
    s.truncate(body);
    body
}

fn scene(s: S, state: c_int, body: c_int, viewport: c_int, strip_wrap: bool) {
    each(s, s.method(body, c"GetDescendants", 1, |_| 0), |node| {
        if is_a(s, node, "LuaSourceContainer") || (strip_wrap && is_a(s, node, "BaseWrap")) {
            s.method(node, c"Destroy", 0, |_| 0);
        }
    });
    s.truncate(viewport);
    let world = new_instance(s, "WorldModel");
    parent(s, world, viewport);
    parent(s, body, world);
    let size = s.method(world, c"GetExtentsSize", 1, |_| 0);
    let distance = 0.8 * s.number(s.field(size, c"Magnitude")) as f32;
    s.num(distance.into());
    s.set(state, c"distance");
    s.truncate(viewport);
    let camera = new_instance(s, "Camera");
    parent(s, camera, viewport);
    for (key, value) in [(c"Ambient", 0.4), (c"LightColor", 1.)] {
        s.call_global(c"Color3", c"new", 1, |s| {
            for _ in 0..3 {
                s.num(value);
            }
            3
        });
        s.set(viewport, key);
        s.truncate(camera);
    }
    translation(s, [0.; 3]);
    s.set(camera, c"Focus");
    s.truncate(camera);
    s.dup(camera);
    s.set(viewport, c"CurrentCamera");
    s.dup(viewport);
    s.set(state, c"viewport");
    s.dup(body);
    s.set(state, c"dummy");
}

pub(super) fn refresh(s: S, state: c_int) {
    push_with(s, 0, &Value::Bool(true));
    s.set(state, c"changed");
    request_frame(s, state, true)
}

fn request_frame(s: S, state: c_int, rebuild: bool) {
    s.truncate(state);
    let width = s.number(s.field(state, c"width")) as i64;
    let height = s.number(s.field(state, c"height")) as i64;
    if s.kind(s.field(state, c"screen")) != T_NIL {
        let dirty = s.number(s.field(state, c"dirty")) as i64;
        s.int(if rebuild { 2 } else { dirty.max(1) });
        s.set(state, c"dirty");
        return;
    }
    if width == 0 {
        return;
    }
    s.truncate(state);
    let old = s.field(state, c"viewport");
    if rebuild || s.kind(old) == T_NIL {
        if s.kind(old) != T_NIL {
            s.method(s.field(old, c"Parent"), c"Destroy", 0, |_| 0);
        }
        for key in [c"track", c"length"] {
            unsafe { (api().pushnil)(s.0) };
            s.set(state, key);
        }
        s.truncate(state);
        let body = dress(s, state, s.field(state, c"body"));
        let viewport = surface(s, width, height);
        scene(s, state, body, viewport, false);
    }
    s.truncate(state);
    let viewport = s.field(state, c"viewport");
    let camera = s.field(viewport, c"CurrentCamera");
    if s.kind(s.field(state, c"view")) == T_NIL {
        let distance = s.number(s.field(state, c"distance")) as f32;
        look_at(s, [0., 0., -distance], [0.; 3]);
    }
    s.set(camera, c"CFrame");
    s.field(s.field(camera, c"CFrame"), c"LookVector");
    s.set(viewport, c"LightDirection");
    capture::<false, false>(s, state, viewport);
}

// PreviewAnimationPlayback #8/#12. Keep the track on the detached dummy
// between readbacks. Rebuild only when the model, clip or viewport changed.
fn pose(s: S, state: c_int, looping: bool) {
    let id = s.number(s.field(state, c"animation")) as u64;
    if id == 0 {
        return;
    }
    let humanoid = by_class(s, s.field(state, c"dummy"), "Humanoid");
    if s.kind(humanoid) == T_NIL {
        return;
    }
    let mut track = s.field(state, c"track");
    if s.kind(track) == T_NIL {
        let clip = new_instance(s, "Animation");
        if id >= 1 << 52 {
            let source = preview::asset(s, state, id);
            s.method(
                s.service(c"AnimationClipProvider"),
                c"RegisterActiveAnimationClip",
                1,
                |s| {
                    s.dup(source);
                    1
                },
            );
        } else {
            s.str(&format!("http://www.roblox.com/asset/?id={id}"));
        }
        s.set(clip, c"AnimationId");
        s.truncate(clip);
        track = s.method(humanoid, c"LoadAnimation", 1, |s| {
            s.dup(clip);
            1
        });
        s.dup(track);
        s.set(state, c"track");
        if looping {
            push_with(s, 0, &Value::Bool(true));
            s.set(track, c"Looped");
            s.method(track, c"Play", 0, |_| 0);
        }
    }
    let animator = by_class(s, humanoid, "Animator");
    let t = s.number(s.field(state, c"playhead"));
    if looping {
        let last = s.number(s.field(state, c"previous"));
        s.method(animator, c"StepAnimations", 0, |s| {
            s.num(t - last);
            1
        });
        s.num(t);
        s.set(state, c"previous");
        return;
    }
    let duration = s.number(s.field(track, c"Length"));
    s.num(duration);
    s.set(state, c"length");
    s.method(track, c"Play", 0, |_| 0);
    for step in [0., if duration > 0. { t % duration } else { t }] {
        s.method(animator, c"StepAnimations", 0, |s| {
            s.num(step);
            1
        });
    }
}

pub(in crate::luau) fn surface(s: S, width: i64, height: i64) -> c_int {
    let screen = new_instance(s, "ScreenGui");
    unsafe { (api().pushboolean)(s.0, 0) };
    s.set(screen, c"Archivable");
    for key in [c"SafeAreaCompatibility", c"ScreenInsets"] {
        s.field(s.field(s.global(c"Enum"), key), c"None");
        s.set(screen, key);
        s.truncate(screen);
    }
    let viewport = new_instance(s, "ViewportFrame");
    parent(s, viewport, screen);
    s.field(s.global(c"Vector2"), c"one");
    s.set(viewport, c"AnchorPoint");
    s.int(1);
    s.set(viewport, c"BackgroundTransparency");
    for (key, w, h) in [(c"Position", 1, 1), (c"Size", width, height)] {
        s.call_global(c"UDim2", c"fromOffset", 1, |s| {
            s.int(w);
            s.int(h);
            2
        });
        s.set(viewport, key);
        s.truncate(viewport);
    }
    viewport
}

pub(in crate::luau) fn capture<const AVATAR: bool, const TILE: bool>(
    s: S,
    state: c_int,
    viewport: c_int,
) {
    s.truncate(viewport);
    let screen = s.field(viewport, c"Parent");
    parent(s, screen, s.service(c"CoreGui"));
    s.dup(screen);
    s.set(state, c"screen");
    if !TILE {
        s.truncate(state);
        pose(s, state, AVATAR);
    }
    s.truncate(state);
    let request = s.number(s.field(state, c"request")) as u64;
    // The bundled mannequin references remote meshes. Allow one second for
    // readback after the fallback, even if the preload never resumes.
    if !AVATAR && !TILE && s.kind(s.field(state, c"preloaded")) == T_NIL {
        FIRST_FRAME_UNTIL.store(crate::frame::clock() + PRELOAD_MS + 1_000, Relaxed);
        s.call_global(c"task", c"delay", 0, |s| {
            s.num(PRELOAD_MS as f64 / 1000.);
            let done = captured::<false, false>;
            unsafe { (api().pushcclosurek)(s.0, done, c"fitting".as_ptr(), 0, std::ptr::null()) };
            s.int(request as i64);
            s.int(-1);
            push_with(s, 0, &Value::Bool(false));
            5
        });
        s.truncate(state);
        let parts = s.method(s.field(state, c"dummy"), c"GetChildren", 1, |_| 0);
        service_call(
            s,
            request,
            s.int(PRELOADED),
            s.service(c"ContentProvider"),
            c"PreloadAsync",
            &[parts],
            captured::<AVATAR, TILE>,
        );
        return;
    }
    next_render::<AVATAR, TILE>(s, request, 0);
}

fn next_render<const AVATAR: bool, const TILE: bool>(s: S, request: u64, phase: i64) {
    let render = s.field(s.service(c"RunService"), c"PreRender");
    service_call(
        s,
        request,
        s.int(phase),
        render,
        c"Wait",
        &[],
        captured::<AVATAR, TILE>,
    );
}

unsafe extern "C-unwind" fn captured<const AVATAR: bool, const TILE: bool>(l: L) -> c_int {
    let s = S(l);
    let request = s.number(1) as u64;
    let phase = s.number(2) as i64;
    let ok = unsafe { (api().toboolean)(l, 3) } != 0;
    let key = if AVATAR {
        avatar_setup::VIEW
    } else if TILE {
        THUMB
    } else {
        STATE
    };
    let state = s.field(REGISTRY, key);
    if s.kind(state) != T_TABLE || s.number(s.field(state, c"request")) as u64 != request {
        if ok && phase == 2 && s.kind(4) != T_NIL {
            s.method(4, c"Destroy", 0, |_| 0);
        }
        return 0;
    }
    s.truncate(state);
    if phase == PRELOADED && ok {
        // PreRender precedes the draw that picks up the last loaded mesh.
        // Let that frame finish before taking the one-shot fitting snapshot.
        next_render::<AVATAR, TILE>(s, request, -1);
        return 0;
    }
    let screen = s.field(state, c"screen");
    let dirty = s.kind(s.field(state, c"dirty")) != T_NIL;
    if phase < 0 {
        // nil = waiting, false = drawing the fallback, true = meshes ready.
        let started = s.kind(s.field(state, c"preloaded")) != T_NIL;
        if started && !ok {
            // A failed initial readback sends no image. Use the same one-shot
            // fallback to retry it, never replacing an in-flight capture.
            if first_frame_pending() && s.kind(screen) == T_NIL {
                request_frame(s, state, false);
            }
            return 0;
        }
        push_with(s, 0, &Value::Bool(ok));
        s.set(state, c"preloaded");
        if started {
            request_frame(s, state, false);
            return 0;
        }
        if !dirty {
            s.truncate(state);
            next_render::<AVATAR, TILE>(s, request, 0);
            return 0;
        }
    }
    if ok && !dirty && phase == 0 {
        let viewport = find(s, screen, "ViewportFrame");
        service_call(
            s,
            request,
            s.int(1),
            viewport,
            c"CaptureSnapshotAsync",
            &[],
            captured::<AVATAR, TILE>,
        );
        return 0;
    }
    if phase < 2 {
        if TILE {
            s.method(screen, c"Destroy", 0, |_| 0);
        } else {
            unsafe { (api().pushnil)(l) };
            s.set(screen, c"Parent");
        }
    }
    if ok && !dirty && phase == 1 && !bytes(s, 4).is_empty() {
        let uri = s.call_global(c"Content", c"fromUri", 1, |s| {
            s.dup(4);
            1
        });
        service_call(
            s,
            request,
            s.int(2),
            s.service(c"AssetService"),
            c"CreateEditableImageAsync",
            &[uri],
            captured::<AVATAR, TILE>,
        );
        return 0;
    }
    let mut image = None;
    if ok && phase == 2 && s.kind(4) != T_NIL {
        if !dirty {
            let size = s.field(4, c"Size");
            let dims = [c"X", c"Y"].map(|key| s.number(s.field(size, key)) as u32);
            let origin = s.field(s.global(c"Vector2"), c"zero");
            let pixels = s.method(4, c"ReadPixelsBuffer", 1, |s| {
                s.dup(origin);
                s.dup(size);
                2
            });
            let data = s.call_global(c"buffer", c"tostring", 1, |s| {
                s.dup(pixels);
                1
            });
            let rgba = bytes(s, data);
            if rgba.len() + 64 <= renium_ipc::MAX_PAYLOAD {
                image = Some((dims, rgba.to_vec()));
            }
        }
        s.method(4, c"Destroy", 0, |_| 0);
    }
    if AVATAR || TILE {
        if TILE {
            unsafe { (api().pushnil)(l) };
            s.set(REGISTRY, key);
        }
        let (dims, pixels) = image.unwrap_or_default();
        send(
            request,
            if TILE {
                Message::AccessoryFitState(Update::Thumbnail(dims, pixels))
            } else {
                Message::AutoSetupState(renium_ipc::AvatarSetupUpdate::Preview(dims, pixels))
            },
        );
        return 0;
    }
    if let Some((dims, pixels)) = image {
        if FIRST_FRAME_UNTIL.load(Relaxed) != 0
            && unsafe { (api().toboolean)(l, s.field(state, c"preloaded")) } != 0
        {
            FIRST_FRAME_UNTIL.store(0, Relaxed);
        }
        let distance = s.number(s.field(state, c"distance")) as f32;
        let duration = s.number(s.field(state, c"length")) as f32;
        let changed = s.kind(s.field(state, c"changed")) != T_NIL;
        unsafe { (api().pushnil)(s.0) };
        s.set(state, c"changed");
        send(
            request,
            Message::AccessoryFitState(Update::PreviewImage(
                dims, pixels, distance, duration, changed,
            )),
        );
    }
    let rebuild = s.number(s.field(state, c"dirty")) == 2.;
    for key in [c"screen", c"dirty"] {
        unsafe { (api().pushnil)(l) };
        s.set(state, key);
    }
    if dirty {
        request_frame(s, state, rebuild);
    }
    0
}
