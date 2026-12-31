//! AvatarImporter/src/thunks and utils/setupImportedAvatar.
use super::avatar::*;
use super::*;
use renium_ipc::{
    AvatarConfiguration, AvatarImport as Action, AvatarImportUpdate as Update, AvatarRig,
    ImportedAvatarTool as Tool, Message,
};

mod configurer;

fn place(s: S, rig: c_int) {
    let base = s.top();
    let world = s.global(c"workspace");
    let camera = find(s, world, "Camera");
    let point = if s.kind(camera) == T_NIL {
        push_with(s, 0, &Value::Vector3([0., 5.2, 0.]))
    } else {
        let cf = s.field(camera, c"CFrame");
        let look = read_vec3(s, s.field(cf, c"LookVector"), [c"X", c"Y", c"Z"]);
        let direction = push_with(s, 0, &Value::Vector3(look.map(|v| v * 10.)));
        let ray = s.call_global(c"Ray", c"new", 1, |s| {
            s.field(cf, c"Position");
            s.dup(direction);
            2
        });
        let hit = s.method(world, c"FindPartOnRay", 2, |s| {
            s.dup(ray);
            1
        });
        s.call_global(c"CFrame", c"new", 1, |s| {
            s.dup(hit);
            1
        });
        s.set(camera, c"Focus");
        hit
    };
    s.method(rig, c"MoveTo", 0, |s| {
        s.dup(point);
        1
    });
    s.truncate(base);
}

fn scales(s: S, rig: c_int, humanoid: c_int, kind: &str) {
    let (scale, body, proportion) = match kind {
        "Rthro" => ("ProportionsNormal", 1., 0.),
        "RthroSlender" => ("ProportionsSlender", 1., 1.),
        "R15" => ("Classic", 0., 0.),
        _ => {
            s.num(2.);
            s.set(humanoid, c"HipHeight");
            return;
        }
    };
    each(s, s.method(rig, c"GetChildren", 1, |_| 0), |part| {
        if is_a(s, part, "MeshPart") {
            let item = named(s, "StringValue", "AvatarPartScaleType");
            s.str(scale);
            s.set(item, c"Value");
            parent(s, item, part);
        }
    });
    s.pop(1);
    unsafe { (api().pushboolean)(s.0, 0) };
    s.set(humanoid, c"AutomaticScalingEnabled");
    for (name, value) in [
        ("HeadScale", 1.),
        ("BodyHeightScale", 1.),
        ("BodyWidthScale", 1.),
        ("BodyDepthScale", 1.),
        ("BodyTypeScale", body),
        ("BodyProportionScale", proportion),
    ] {
        if s.kind(find(s, humanoid, name)) == T_NIL {
            let item = named(s, "NumberValue", name);
            s.num(value);
            s.set(item, c"Value");
            parent(s, item, humanoid);
        }
        s.truncate(humanoid);
    }
    unsafe { (api().pushboolean)(s.0, 1) };
    s.set(humanoid, c"AutomaticScalingEnabled");
}

fn setup(s: S, rig: c_int, kind: &str) -> Option<Box<AvatarConfiguration>> {
    let humanoid = by_class(s, rig, "Humanoid");
    if s.kind(humanoid) == T_NIL {
        place(s, rig);
        return None;
    }
    s.str(&format!("Imported{kind}Rig"));
    s.set(rig, c"Name");
    let head = find(s, rig, "Head");
    if s.kind(head) != T_NIL
        && s.text(s.field(head, c"TextureID")).as_deref() == Some("")
        && s.kind(s.method(head, c"FindFirstChildWhichIsA", 1, |s| {
            s.str("FaceControls");
            1
        })) == T_NIL
    {
        let decal = named(s, "Decal", "face");
        s.str("rbxasset://textures/face.png");
        s.set(decal, c"Texture");
        parent(s, decal, head);
    }
    s.truncate(humanoid);
    scales(s, rig, humanoid, kind);
    place(s, rig);
    let selection = s.service(c"Selection");
    s.method(selection, c"Set", 0, |s| {
        unsafe { (api().createtable)(s.0, 1, 0) };
        let list = s.top();
        s.int(1);
        s.dup(rig);
        unsafe { (api().rawset)(s.0, list) };
        1
    });
    s.truncate(rig);
    let group = configurer::rigs::create(s, rig);
    Some(configurer::fields::read(s, group))
}

unsafe extern "C-unwind" fn detected(l: L) -> c_int {
    let request = S(l).number(GLOBALS - 1) as u64;
    let r15 = unsafe { (api().toboolean)(l, 1) } != 0;
    send(request, Message::AvatarImportState(Update::Detected(r15)));
    0
}

unsafe extern "C-unwind" fn imported(l: L) -> c_int {
    let s = S(l);
    let request = s.number(1) as u64;
    let kind = s.text(2).unwrap_or_default();
    let update = if unsafe { (api().toboolean)(l, 3) } == 0 {
        let error = s.text(4).unwrap_or_default();
        let key = "Studio.App.IdeDoc.NoFBXFileSelected";
        if !kind.is_empty() && crate::texts::says(&error, key, "No FBX file selected") {
            Update::Cancelled
        } else {
            Update::Error(error)
        }
    } else if kind.is_empty() {
        // Detection normally completes through the redirectRig callback.
        let Some(error) = s.text(4) else { return 0 };
        Update::Error(error)
    } else {
        Update::Imported(setup(s, 4, &kind))
    };
    send(request, Message::AvatarImportState(update));
    0
}

pub(super) fn handle(l: L, request: u64, action: Action) {
    let check = action == Action::CheckAccess;
    let allowed = internal_tool_allowed(l, "DebugEnableRobloxAvatarItemConfigurer", check);
    if check || !allowed {
        return send(
            request,
            Message::AvatarImportState(Update::Allowed(allowed)),
        );
    }
    if let Err(e) = run(l, |t| {
        let s = S(t);
        let (owner, method, kind) = match action {
            Action::Detect => {
                let service = s.service(c"AvatarImportService");
                s.int(request as i64);
                unsafe {
                    (api().pushcclosurek)(t, detected, c"redirectRig".as_ptr(), 1, std::ptr::null())
                };
                (service, c"LoadRigAndDetectType", String::new())
            }
            Action::Import(rig) | Action::ImportLoaded(rig) => {
                let (owner, method) = if matches!(action, Action::Import(_)) {
                    (s.global(c"plugin"), c"ImportFbxRig")
                } else {
                    (
                        s.service(c"AvatarImportService"),
                        c"ImportFbxRigWithoutSceneLoad",
                    )
                };
                unsafe { (api().pushboolean)(t, (rig != AvatarRig::Custom) as c_int) };
                (owner, method, format!("{rig:?}"))
            }
            Action::Existing(Tool::Configure) => {
                let data = configurer::fields::existing(s);
                return send(request, Message::AvatarImportState(Update::Imported(data)));
            }
            Action::Existing(Tool::Export) => return configurer::export(s),
            Action::Existing(Tool::Test) => return configurer::test(s),
            Action::Apply(ref data) => return configurer::fields::apply(s, data),
            Action::CheckAccess => unreachable!(),
        };
        let arg = s.top();
        service_call(s, request, s.str(&kind), owner, method, &[arg], imported);
    }) {
        if matches!(action, Action::Existing(_) | Action::Apply(_)) {
            fail(request, &e);
        } else {
            send(request, Message::AvatarImportState(Update::Error(e)));
        }
    }
}
