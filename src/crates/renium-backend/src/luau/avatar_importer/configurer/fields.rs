//! AvatarImporter RigFunctions and Configurer._onFinished.
use super::*;
use renium_ipc::AVATAR_LIMBS;

const TEXTURES: [&CStr; 2] = [c"BaseTextureId", c"OverlayTextureId"];

fn asset_base(s: S) -> String {
    let base = s.top();
    let url = s
        .text(s.field(s.service(c"ContentProvider"), c"BaseUrl"))
        .unwrap();
    s.truncate(base);
    url + "asset/?id="
}

fn property(s: S, item: c_int, key: &CStr) -> Option<String> {
    if s.kind(item) == T_NIL {
        return None;
    }
    let value = s.field(item, key);
    let text = if s.kind(value) == T_NUMBER {
        (s.number(value) != 0.).then(|| String::from_utf8_lossy(bytes(s, value)).into_owned())
    } else {
        s.text(value).filter(|v| !v.is_empty())
    };
    s.pop(1);
    text
}

fn face(s: S, rig: c_int, r15: bool) -> Option<String> {
    let head = find(s, rig, "Head");
    if s.kind(head) == T_NIL {
        return None;
    }
    if r15
        && is_a(s, head, "MeshPart")
        && let Some(id) = property(s, head, c"TextureID")
    {
        return Some(id);
    }
    property(s, find(s, head, "face"), c"Texture").filter(|v| v != "rbxasset://textures/face.png")
}

pub(in super::super) fn existing(s: S) -> Option<Box<AvatarConfiguration>> {
    let group = find(s, s.global(c"workspace"), "ImportedFbx");
    (s.kind(group) != T_NIL).then(|| read(s, group))
}

pub(in super::super) fn read(s: S, group: c_int) -> Box<AvatarConfiguration> {
    package::create(s, group);
    // Configurer.createEntryField inherits this from an unstyled TextBox.
    let field = new_instance(s, "TextBox");
    let clear_on_focus =
        unsafe { (api().toboolean)(s.0, s.field(field, c"ClearTextOnFocus")) } != 0;
    s.truncate(group);
    let mut data = Box::new(AvatarConfiguration {
        base: asset_base(s),
        clear_on_focus,
        ..Default::default()
    });
    let r6 = find(s, group, "R6");
    if s.kind(r6) != T_NIL {
        data.face = face(s, r6, false).unwrap_or_default();
        s.truncate(r6);
        each(s, s.method(r6, c"GetChildren", 1, |_| 0), |item| {
            let (key, mesh) = if is_a(s, item, "CharacterMesh") {
                for (id, field) in data.textures.iter_mut().zip(TEXTURES) {
                    if id.is_empty() {
                        *id = property(s, item, field).unwrap_or_default()
                    }
                }
                (name(s, s.field(item, c"BodyPart")), item)
            } else if is_a(s, item, "Part") {
                (name(s, item), special_mesh(s, item))
            } else {
                return;
            };
            if let Some(i) = AVATAR_LIMBS.iter().position(|&(part, _)| part == key)
                && data.meshes[i].is_empty()
            {
                data.meshes[i] = property(s, mesh, c"MeshId").unwrap_or_default();
            }
        });
    }
    s.truncate(group);
    let artist = find(s, group, "R15ArtistIntent");
    if s.kind(artist) != T_NIL {
        if data.face.is_empty() {
            data.face = face(s, artist, true).unwrap_or_default();
        }
        for (i, &(_, key)) in AVATAR_LIMBS.iter().enumerate() {
            for part in parts(key) {
                s.truncate(artist);
                if let Some(id) = property(s, find(s, artist, part), c"TextureID") {
                    data.limbs[i] = id;
                    break;
                }
            }
        }
    }
    data
}

fn number(s: S, text: &str) -> Option<f64> {
    let mut valid = 0;
    let value = unsafe { (api().tonumberx)(s.0, s.str(text), &mut valid) };
    s.pop(1);
    (valid != 0).then_some(value)
}

fn content(s: S, base: &str, value: &str) -> String {
    if number(s, value).is_some() {
        format!("{base}{value}")
    } else {
        value.to_owned()
    }
}

fn add_face(s: S, rig: c_int, url: &str) {
    if url.is_empty() {
        return;
    }
    let head = find(s, rig, "Head");
    if s.kind(head) == T_NIL
        || (is_a(s, head, "MeshPart") && property(s, head, c"TextureID").is_some())
    {
        return;
    }
    let mut face = find(s, head, "face");
    if s.kind(face) == T_NIL {
        face = named(s, "Decal", "face");
        parent(s, face, head);
    }
    s.str(url);
    s.set(face, c"Texture");
}

// RigFunctions applies the TextBox string directly. Let each CharacterMesh
// setter do its own conversion and catch failures independently.
fn apply_textures(s: S, rig: c_int, values: &[String; 2]) {
    unsafe extern "C-unwind" fn assign(l: L) -> c_int {
        let s = S(l);
        s.set(1, TEXTURES[s.number(2) as usize]);
        0
    }

    if values.iter().all(String::is_empty) {
        return;
    }
    let a = api();
    let pcall = s.global(c"pcall");
    let name = c"applyCharacterMeshPropertyToRig";
    unsafe { (a.pushcclosurek)(s.0, assign, name.as_ptr(), 0, std::ptr::null()) };
    let setter = s.top();
    for (i, value) in values.iter().enumerate() {
        if value.is_empty() {
            continue;
        }
        let id = s.str(value);
        each(s, s.method(rig, c"GetChildren", 1, |_| 0), |item| {
            if !is_a(s, item, "CharacterMesh") {
                return;
            }
            s.dup(pcall);
            s.dup(setter);
            s.dup(item);
            s.int(i as i64);
            s.dup(id);
            unsafe { (a.call)(s.0, 4, 2) };
            if unsafe { (a.toboolean)(s.0, -2) } == 0 {
                let error = s.text(-1).unwrap_or_default();
                let trace = s
                    .text(s.call_global(c"debug", c"traceback", 1, |_| 0))
                    .unwrap_or_default();
                let key = TEXTURES[i].to_str().unwrap();
                s.global(c"warn");
                s.str(&format!(
                    "Expected CharacterMesh property, got {key}\nError: {error}\nTraceback: {trace}"
                ));
                unsafe { (a.call)(s.0, 1, 0) };
            }
        });
        s.truncate(setter);
    }
    s.truncate(pcall - 1);
}

pub(in super::super) fn apply(s: S, data: &AvatarConfiguration) {
    let group = find(s, s.global(c"workspace"), "ImportedFbx");
    if s.kind(group) == T_NIL {
        return;
    }
    let base = asset_base(s);
    let face = content(s, &base, &data.face);
    for model in ["R15ArtistIntent", "R15Fixed"] {
        let rig = find(s, group, model);
        if s.kind(rig) != T_NIL {
            for ((_, key), id) in AVATAR_LIMBS.into_iter().zip(&data.limbs) {
                if id.is_empty() {
                    continue;
                }
                let url = content(s, &base, id);
                for part in parts(key) {
                    let child = find(s, rig, part);
                    if s.kind(child) != T_NIL {
                        s.str(&url);
                        s.set(child, c"TextureID");
                    }
                    s.truncate(rig);
                }
            }
            add_face(s, rig, &face);
        }
        s.truncate(group);
    }
    let r6 = find(s, group, "R6");
    if s.kind(r6) == T_NIL {
        return;
    }
    let body = s.field(s.global(c"Enum"), c"BodyPart");
    each(s, s.method(body, c"GetEnumItems", 1, |_| 0), |part| {
        let key = name(s, part);
        let Some(i) = AVATAR_LIMBS
            .iter()
            .position(|&(k, _)| k == key && k != "Head")
        else {
            return;
        };
        let Some(id) = number(s, &data.meshes[i]) else {
            return;
        };
        let mesh = character_part(s, r6, &key, true).unwrap_or_else(|| {
            let mesh = new_instance(s, "CharacterMesh");
            s.dup(part);
            s.set(mesh, c"BodyPart");
            parent(s, mesh, r6);
            mesh
        });
        s.num(id);
        s.set(mesh, c"MeshId");
    });
    s.truncate(r6);
    if let Some(id) = number(s, &data.meshes[0])
        && let Some(head) = character_part(s, r6, "Head", false)
    {
        let mesh = special_mesh(s, head);
        if s.kind(mesh) != T_NIL {
            let id = String::from_utf8_lossy(bytes(s, s.num(id)));
            s.str(&format!("{base}{id}"));
            s.set(mesh, c"MeshId");
        }
    }
    s.truncate(r6);
    apply_textures(s, r6, &data.textures);
    add_face(s, r6, &face);
}
