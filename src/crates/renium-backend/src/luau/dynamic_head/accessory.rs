//! InputAccessoryTypeScreen and ProcessAccessory.
use super::*;

pub(super) fn options(s: S, rig: c_int) -> (Vec<String>, String) {
    let types = s.field(s.global(c"Enum"), c"AccessoryType");
    let mut options = Vec::new();
    each(s, s.method(types, c"GetEnumItems", 1, |_| 0), |value| {
        options.push(s.text(s.field(value, c"Name")).unwrap());
    });

    let mut handle = None;
    each(s, s.method(rig, c"GetChildren", 1, |_| 0), |part| {
        if handle.is_none()
            && is_a(s, part, "MeshPart")
            && s.kind(by_class(s, part, "WrapLayer")) != T_NIL
        {
            handle = s.text(s.field(part, c"Name"));
        }
    });
    let name = handle.unwrap_or_default().to_ascii_lowercase();
    let inferred = if name.contains("eyebrow") {
        "Eyebrow"
    } else if name.contains("eyelash") {
        "Eyelash"
    } else {
        "Unknown"
    };
    (options, inferred.into())
}

fn prepare(s: S, source: c_int, face: c_int, maps: &[String; 4], asset: &str) {
    let root = folder(s, asset);
    let accessory = new_instance(s, "Accessory");
    let handle = s.method(source, c"Clone", 1, |_| 0);
    each(s, s.method(handle, c"GetDescendants", 1, |_| 0), |child| {
        if is_a(s, child, "Attachment") {
            let name = s.text(s.field(child, c"Name")).unwrap();
            if !name.ends_with("Attachment") {
                s.str(&format!("{name}Attachment"));
                s.set(child, c"Name");
            }
        } else if !is_a(s, child, "WrapLayer") && !is_a(s, child, "SurfaceAppearance") {
            s.method(child, c"Destroy", 0, |_| 0);
        }
    });
    let layer = by_class(s, handle, "WrapLayer");
    s.str("WrapLayer");
    s.set(layer, c"Name");
    s.truncate(handle);
    apply_surface(s, handle, maps);
    if s.text(s.field(source, c"TextureID")).as_deref() == Some("") && maps[0].is_empty() {
        s.call_global(c"BrickColor", c"new", 1, |s| {
            s.str("Really black");
            1
        });
        s.set(handle, c"BrickColor");
    }
    s.truncate(handle);
    parent(s, s.method(face, c"Clone", 1, |_| 0), handle);
    s.str("Handle");
    s.set(handle, c"Name");
    parent(s, handle, accessory);
    parent(s, accessory, root);
    parent(s, root, s.global(c"workspace"));
}

pub(super) fn process(s: S, rig: c_int, maps: &[String; 4], kind: &str) -> Result<(), String> {
    let descendants = s.method(rig, c"GetDescendants", 1, |_| 0);
    let mut has_layer = false;
    each(s, descendants, |item| {
        has_layer |= is_a(s, item, "WrapLayer")
    });
    if !has_layer {
        return Err("Layered Clothing items not found!".into());
    }
    let root = find(s, rig, "RootPart");
    if s.kind(root) == T_NIL {
        return Err(r#"Unable to find Part named "RootPart""#.into());
    }
    let face = find(s, root, "FaceFront");
    if !is_a(s, face, "Attachment") {
        return Err(r#"Unable to find Attachment named "FaceFront" in RootPart"#.into());
    }
    // ProcessAccessory's Enum.AccessoryType -> Enum.AssetType table.
    let asset = match kind {
        "Hat" => "Hat".into(),
        "Hair" | "Face" | "Neck" | "Shoulder" | "Front" | "Back" | "Waist" | "TShirt" | "Shirt"
        | "Pants" | "Jacket" | "Sweater" | "Shorts" | "LeftShoe" | "RightShoe" | "DressSkirt"
        | "Eyebrow" | "Eyelash" => format!("{kind}Accessory"),
        _ => return Err(format!("Unknown accessory type: {kind}")),
    };
    each(s, s.dup(descendants), |layer| {
        if !is_a(s, layer, "WrapLayer") {
            return;
        }
        let source = s.field(layer, c"Parent");
        if is_a(s, source, "MeshPart") {
            prepare(s, source, face, maps, &asset);
        } else {
            let name = s.text(s.method(layer, c"GetFullName", 1, |_| 0)).unwrap();
            s.global(c"warn");
            s.str(&format!("Ignoring '{name}'"));
            unsafe { (api().call)(s.0, 1, 0) };
        }
    });
    Ok(())
}
