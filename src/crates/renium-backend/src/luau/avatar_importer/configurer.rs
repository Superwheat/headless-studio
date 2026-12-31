//! AvatarImporter/src/configurer: existing ImportedFbx and PackageExport models.
use super::*;

pub(super) mod fields;
mod package;
pub(super) mod rigs;

const LIMBS: [(&str, &[&str]); 6] = [
    ("Head", &["Head"]),
    ("Torso", &["UpperTorso", "LowerTorso"]),
    (
        "Right Arm",
        &["RightUpperArm", "RightLowerArm", "RightHand"],
    ),
    ("Left Arm", &["LeftUpperArm", "LeftLowerArm", "LeftHand"]),
    (
        "Right Leg",
        &["RightUpperLeg", "RightLowerLeg", "RightFoot"],
    ),
    ("Left Leg", &["LeftUpperLeg", "LeftLowerLeg", "LeftFoot"]),
];

fn parts(key: &str) -> &'static [&'static str] {
    LIMBS.iter().find(|(name, _)| *name == key).unwrap().1
}

fn special_mesh(s: S, part: c_int) -> c_int {
    s.method(part, c"FindFirstChildWhichIsA", 1, |s| {
        s.str("SpecialMesh");
        1
    })
}

fn character_part(s: S, rig: c_int, key: &str, mesh: bool) -> Option<c_int> {
    let list = s.method(rig, c"GetChildren", 1, |_| 0);
    for i in 1..=unsafe { (api().objlen)(s.0, list) } {
        unsafe { (api().rawgeti)(s.0, list, i) };
        let part = s.top();
        let matches = if mesh {
            is_a(s, part, "CharacterMesh")
                && name(s, s.field(part, c"BodyPart"))
                    .chars()
                    .eq(key.chars().filter(|c| *c != ' '))
        } else {
            is_a(s, part, "Part") && name(s, part) == key
        };
        if matches {
            s.truncate(part);
            return Some(part);
        }
        s.truncate(list);
    }
    s.pop(1);
    None
}

fn remove_named(s: S, owner: c_int, name: &str) {
    each(s, s.method(owner, c"GetChildren", 1, |_| 0), |child| {
        if s.text(s.field(child, c"Name")).as_deref() == Some(name) {
            s.method(child, c"Destroy", 0, |_| 0);
        }
    });
    s.pop(1);
}

pub(super) fn export(s: S) {
    let package = find(s, s.service(c"ServerStorage"), "PackageExport");
    if s.kind(package) != T_NIL {
        let groups = s.method(package, c"GetChildren", 1, |_| 0);
        export_groups(s, groups, |group, name| {
            if name.as_str() == "Head" {
                let head = find(s, group, "R15ArtistIntent");
                if s.kind(head) != T_NIL {
                    return head;
                }
            }
            group
        });
    }
}

pub(super) fn test(s: S) {
    let world = s.global(c"workspace");
    let imported = find(s, world, "ImportedFbx");
    if s.kind(imported) == T_NIL {
        return;
    }
    let rig = find(s, imported, "R15ArtistIntent");
    if s.kind(rig) == T_NIL {
        return;
    }
    let starter = s.service(c"StarterPlayer");
    remove_named(s, starter, "StarterCharacter");
    let clone = s.method(rig, c"Clone", 1, |_| 0);
    each(s, s.method(world, c"GetChildren", 1, |_| 0), |item| {
        if is_a(s, item, "Accessory") {
            parent(s, s.method(item, c"Clone", 1, |_| 0), clone);
        }
    });
    s.str("StarterCharacter");
    s.set(clone, c"Name");
    parent(s, clone, starter);
}
