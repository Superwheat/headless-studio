//! CageMeshMigrationTool/root/src/Thunks.
use super::avatar::*;
use super::*;
use renium_ipc::{CageMeshAction as Action, Message};

mod import;

const TAG: &str = "CageMeshMigrationToolAsset";

fn export(s: S) {
    export_groups(s, tagged(s, TAG), |folder, name| {
        if name.as_str() != "Head_SpecialMesh" {
            name.push_str("_caged");
        }
        folder
    });
}

fn clean(s: S) {
    let world = s.global(c"workspace");
    each(s, tagged(s, TAG), |item| {
        s.method(item, c"Destroy", 0, |_| 0);
    });
    s.truncate(world);
    // Clean uses only direct Workspace models from the Avatar Importer.
    each(s, s.method(world, c"GetChildren", 1, |_| 0), |model| {
        if is_a(s, model, "Model")
            && matches!(
                s.text(s.field(model, c"Name")).as_deref(),
                Some(
                    "ImportedRthroRig"
                        | "ImportedRthroSlenderRig"
                        | "ImportedR15Rig"
                        | "FBXImportGeneric"
                )
            )
        {
            s.method(model, c"Destroy", 0, |_| 0);
        }
    });
}

fn fix_stiffness(s: S) {
    let descendants = s.method(s.global(c"workspace"), c"GetDescendants", 1, |_| 0);
    each(s, descendants, |item| {
        if is_a(s, item, "WrapTarget") {
            s.num(1.);
            s.set(item, c"Stiffness");
        }
    });
}

fn replace_parts(s: S, world: c_int, collection: c_int, humanoid: c_int) {
    let parts = s.field(s.global(c"Enum"), c"BodyPartR15");
    let replace = |part, name: &str| {
        s.method(humanoid, c"ReplaceBodyPartR15", 0, |s| {
            s.field(parts, &cstr(name));
            s.method(part, c"Clone", 1, |_| 0);
            2
        });
    };
    each(s, s.method(world, c"GetChildren", 1, |_| 0), |folder| {
        if !is_a(s, folder, "Folder") {
            return;
        }
        let tagged = s.method(collection, c"HasTag", 1, |s| {
            s.dup(folder);
            s.str(TAG);
            2
        });
        if unsafe { (api().toboolean)(s.0, tagged) } == 0 {
            return;
        }
        let head = s.text(s.field(folder, c"Name")).as_deref() == Some("Head");
        s.truncate(folder);
        each(s, s.method(folder, c"GetChildren", 1, |_| 0), |child| {
            if head && is_a(s, child, "MeshPart") {
                replace(child, "Head");
            } else if s.text(s.field(child, c"Name")).as_deref() == Some("R15ArtistIntent") {
                s.truncate(child);
                each(s, s.method(child, c"GetChildren", 1, |_| 0), |part| {
                    if is_a(s, part, "MeshPart") {
                        let name = s.text(s.field(part, c"Name")).unwrap();
                        s.pop(1);
                        replace(part, &name);
                    }
                });
            }
        });
    });
}

fn force_scale(s: S, humanoid: c_int, name: &str, value: Option<f64>) {
    let base = s.top();
    let existing = find(s, humanoid, name);
    if s.kind(existing) != T_NIL {
        s.method(existing, c"Destroy", 0, |_| 0);
    }
    let scale = named(s, "NumberValue", name);
    if let Some(value) = value {
        s.num(value);
    } else {
        unsafe { (api().pushnil)(s.0) };
    }
    s.set(scale, c"Value");
    parent(s, scale, humanoid);
    s.truncate(base);
}

unsafe extern "C-unwind" fn test_rig(l: L) -> c_int {
    let s = S(l);
    if unsafe { (api().toboolean)(l, 3) } == 0 {
        fail(s.number(1) as u64, &s.text(4).unwrap_or_default());
        return 0;
    }
    let children = s.method(4, c"GetChildren", 1, |_| 0);
    unsafe { (api().rawgeti)(l, children, 1) };
    let rig = s.top();
    s.str("StarterCharacter");
    s.set(rig, c"Name");
    let world = s.global(c"workspace");
    let collection = s.service(c"CollectionService");
    s.method(collection, c"AddTag", 0, |s| {
        s.dup(rig);
        s.str(TAG);
        2
    });
    let humanoid = by_class(s, rig, "Humanoid");
    replace_parts(s, world, collection, humanoid);
    s.truncate(humanoid);
    for name in [
        "BodyDepthScale",
        "BodyHeightScale",
        "BodyWidthScale",
        "HeadScale",
    ] {
        force_scale(s, humanoid, name, Some(1.));
    }
    let scale = find(s, s.field(rig, c"Head"), "AvatarPartScaleType");
    let value = (s.kind(scale) != T_NIL)
        .then(|| s.text(s.field(scale, c"Value")))
        .flatten();
    let (body, proportion) = match value.as_deref().unwrap_or("Classic") {
        "Classic" => (Some(0.), Some(0.)),
        "ProportionsNormal" => (Some(1.), Some(0.)),
        "ProportionsSlender" => (Some(1.), Some(1.)),
        _ => (None, None),
    };
    force_scale(s, humanoid, "BodyTypeScale", body);
    force_scale(s, humanoid, "BodyProportionScale", proportion);
    s.method(humanoid, c"BuildRigFromAttachments", 0, |_| 0);
    parent(s, rig, world);
    0
}

pub(super) fn handle(l: L, request: u64, action: Action) {
    let check = action == Action::CheckAccess;
    let allowed = internal_tool_allowed(l, "DebugCageMeshMigrationTool", check);
    if check || !allowed {
        return send(request, Message::CageMeshAllowed(allowed));
    }
    if let Err(e) = run(l, |t| match action {
        Action::Import { kind, id, rig } => import::start(S(t), request, kind, id, rig),
        Action::Export => export(S(t)),
        Action::Clean => clean(S(t)),
        Action::Test => {
            let s = S(t);
            let insert = s.service(c"InsertService");
            service_call(
                s,
                request,
                s.str(""),
                insert,
                c"LoadAsset",
                &[s.int(1664543044)],
                test_rig,
            );
        }
        Action::FixStiffness => fix_stiffness(S(t)),
        Action::CheckAccess => unreachable!(),
    }) {
        fail(request, &e);
    }
}
