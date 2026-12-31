//! DynamicHeadExportTool/Src/Thunks and Util/getOwnershipTransferAssetIds.
use super::avatar::*;
use super::*;
use renium_ipc::{DynamicHeadRequest as Request, DynamicHeadUpdate as Update, Message};

mod accessory;

const TAG: &str = "DynamicHeadExportTool";
const MAPS: [&CStr; 4] = [c"ColorMap", c"MetalnessMap", c"NormalMap", c"RoughnessMap"];

fn folder(s: S, name: &str) -> c_int {
    let root = named(s, "Folder", name);
    s.method(root, c"AddTag", 0, |s| {
        s.str(TAG);
        1
    });
    root
}

fn mood(s: S, id: &str) {
    let root = folder(s, "MoodAnimation");
    let r15 = named(s, "Folder", "R15Anim");
    parent(s, r15, root);
    let value = named(s, "StringValue", "mood");
    parent(s, value, r15);
    let animation = named(s, "Animation", "Animation1");
    s.str(&format!("rbxassetid://{id}"));
    s.set(animation, c"AnimationId");
    parent(s, animation, value);
    parent(s, root, s.global(c"workspace"));
}

fn push_asset(s: S, value: &str) {
    if !value.is_empty() && value.bytes().all(|c| c.is_ascii_digit()) {
        s.str(&format!("rbxassetid://{value}"));
    } else {
        s.str(value);
    }
}

fn apply_surface(s: S, part: c_int, maps: &[String; 4]) {
    if maps.iter().all(String::is_empty) {
        return;
    }
    let surface = new_instance(s, "SurfaceAppearance");
    for (field, value) in MAPS.into_iter().zip(maps) {
        push_asset(s, value);
        s.set(surface, field);
    }
    parent(s, surface, part);
    s.str("");
    s.set(part, c"TextureID");
    s.pop(2);
}

fn process_head(s: S, rig: c_int, maps: &[String; 4]) -> Result<(), String> {
    let source = find(s, rig, "Head");
    if !is_a(s, source, "MeshPart") {
        return Err(r#"Unable to find MeshPart named "Head""#.into());
    }
    let root = folder(s, "Head");
    let head = s.method(source, c"Clone", 1, |_| 0);
    parent(s, head, root);
    apply_surface(s, head, maps);
    for (name, class) in [
        ("AvatarPartScaleType", "StringValue"),
        ("FaceCenterAttachment", "Attachment"),
        ("FaceFrontAttachment", "Attachment"),
        ("HairAttachment", "Attachment"),
        ("HatAttachment", "Attachment"),
        ("NeckRigAttachment", "Attachment"),
    ] {
        if !is_a(s, find(s, head, name), class) {
            return Err(format!("Unable to find {name}"));
        }
        s.pop(1);
    }
    for class in ["WrapTarget", "FaceControls"] {
        let child = by_class(s, head, class);
        if s.kind(child) == T_NIL {
            return Err(format!("Unable to find {class}"));
        }
        s.pop(1);
    }
    each(s, s.method(head, c"GetDescendants", 1, |_| 0), |child| {
        if is_a(s, child, "Motor6D")
            || is_a(s, child, "Vector3Value")
                && matches!(
                    s.text(s.field(child, c"Name")).as_deref(),
                    Some("OriginalSize" | "OriginalPosition")
                )
        {
            s.method(child, c"Destroy", 0, |_| 0);
        }
    });
    parent(s, root, s.global(c"workspace"));
    s.truncate(source);

    // The legacy special mesh uses the original head's direct attachments only.
    let root = folder(s, "Head_Special");
    let mesh = new_instance(s, "SpecialMesh");
    parent(s, mesh, root);
    s.field(source, c"MeshId");
    s.set(mesh, c"MeshId");
    if maps.iter().all(String::is_empty) {
        s.field(source, c"TextureID");
    } else {
        push_asset(s, &maps[0]);
    }
    s.set(mesh, c"TextureId");
    s.truncate(mesh);
    if s.kind(find(s, source, "face")) == T_NIL && s.kind(find(s, source, "Face")) == T_NIL {
        s.method(mesh, c"AddTag", 0, |s| {
            s.str("NoFace");
            1
        });
    }
    s.truncate(mesh);
    each(s, s.method(source, c"GetChildren", 1, |_| 0), |child| {
        if s.text(s.field(child, c"ClassName")).as_deref() == Some("Attachment") {
            let position = new_instance(s, "Vector3Value");
            s.field(child, c"Name");
            s.set(position, c"Name");
            s.field(child, c"Position");
            s.set(position, c"Value");
            parent(s, position, mesh);
        }
    });
    s.truncate(mesh);
    let scale = find(s, source, "AvatarPartScaleType");
    parent(s, s.method(scale, c"Clone", 1, |_| 0), mesh);
    parent(s, root, s.global(c"workspace"));
    Ok(())
}

fn collect(s: S, set: c_int, item: c_int) {
    let fields: &[&CStr] = match s.text(s.field(item, c"ClassName")).as_deref() {
        Some("MeshPart") => &[c"MeshId", c"TextureID"],
        Some("SpecialMesh") => &[c"MeshId", c"TextureId"],
        Some("Animation") => &[c"AnimationId"],
        Some("SurfaceAppearance") => &MAPS,
        _ => &[],
    };
    s.pop(1);
    for field in fields {
        let value = s.field(item, field);
        if let Some(text) = s.text(value) {
            // The plugin keys its set by the captured digit string, including leading zeroes.
            let digits = text.rsplit(|c: char| !c.is_ascii_digit()).next().unwrap();
            s.pop(1);
            if digits.is_empty() {
                continue;
            }
            s.str(digits);
        } else if s.kind(value) != T_NUMBER {
            s.pop(1);
            continue;
        }
        unsafe {
            (api().pushboolean)(s.0, 1);
            (api().rawset)(s.0, set);
        }
    }
}

fn ownership(s: S) -> String {
    // Keep the set in the engine to preserve Luau iteration order.
    unsafe { (api().createtable)(s.0, 0, 0) };
    let set = s.top();
    let list = tagged(s, TAG);
    each(s, list, |root| {
        collect(s, set, root);
        let descendants = s.method(root, c"GetDescendants", 1, |_| 0);
        each(s, descendants, |item| collect(s, set, item));
    });
    s.truncate(set);
    let mut ids = Vec::new();
    unsafe { (api().pushnil)(s.0) };
    while unsafe { (api().next)(s.0, set) } != 0 {
        ids.push(s.text(-2).unwrap_or_else(|| s.number(-2).to_string()));
        s.pop(1);
    }
    s.pop(1);
    ids.join("\n")
}

fn export(s: S) -> String {
    let selection = s.service(c"Selection");
    let original = s.method(selection, c"Get", 1, |_| 0);
    s.method(
        s.service(c"PublishService"),
        c"PublishDescendantAssets",
        0,
        |s| {
            s.global(c"workspace");
            1
        },
    );
    s.truncate(original);
    let text = ownership(s);
    each(s, tagged(s, TAG), |root| {
        s.method(selection, c"Set", 0, |s| {
            s.method(root, c"GetChildren", 1, |_| 0);
            1
        });
        s.method(s.global(c"plugin"), c"PromptSaveSelection", 0, |s| {
            s.field(root, c"Name");
            1
        });
    });
    s.method(selection, c"Set", 0, |s| {
        s.dup(original);
        1
    });
    text
}

pub(super) fn handle(l: L, request: u64, action: Request) {
    let respond = |state| send(request, Message::DynamicHeadState(state));
    let check = action == Request::CheckAccess;
    let allowed = internal_tool_allowed(l, "DebugDynamicHeadExportTool", check);
    if check || !allowed {
        return respond(Update::Allowed(allowed));
    }
    if let Request::AccessoryTypes(rig) = action {
        let mut choices = Default::default();
        let result = run(l, |t| {
            let s = S(t);
            let model = instance_with(s, s.field(REGISTRY, c"renium.objs"), rig);
            choices = accessory::options(s, model);
        });
        return respond(Update::AccessoryTypes(result.map(|_| choices)));
    }
    let mut update = None;
    if let Err(error) = run(l, |t| match &action {
        Request::Mood(id) => mood(S(t), id),
        Request::Head { rig, maps } | Request::Accessory { rig, maps, .. } => {
            let s = S(t);
            let model = instance_with(s, s.field(REGISTRY, c"renium.objs"), *rig);
            update = match &action {
                Request::Accessory { kind, .. } => accessory::process(s, model, maps, kind)
                    .err()
                    .map(Update::Error),
                _ => process_head(s, model, maps).err().map(Update::Error),
            };
        }
        Request::Ownership => update = Some(Update::Ownership(ownership(S(t)))),
        Request::Export => update = Some(Update::Ownership(export(S(t)))),
        Request::CheckAccess | Request::AccessoryTypes(_) => unreachable!(),
    }) {
        return respond(Update::Error(error));
    }
    if let Some(state) = update {
        respond(state);
    }
}
