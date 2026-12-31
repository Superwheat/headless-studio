//! MaterialPicker/Src/MainPlugin selectedMaterialConnection.
use super::*;
use renium_ipc::materials::{Generation, Material};

const CONNECTION: &CStr = c"renium.materialConnection";
const BASE: &CStr = c"renium.materialBase";
const VARIANT: &CStr = c"renium.materialVariant";

fn disconnect(s: S) {
    let old = s.field(REGISTRY, CONNECTION);
    if s.kind(old) != T_NIL {
        s.method(old, c"Disconnect", 0, |_| 0);
        unsafe { (api().pushnil)(s.0) };
        s.set(REGISTRY, CONNECTION);
    }
}

fn lookup(s: S, material: &Material) -> c_int {
    let service = s.service(c"MaterialService");
    let base = s.field(
        s.field(s.global(c"Enum"), c"Material"),
        &cstr(&material.base),
    );
    if material.variant.is_empty() {
        s.method(service, c"GetMaterialOverrideChanged", 1, |s| {
            s.dup(base);
            1
        })
    } else {
        s.method(service, c"GetMaterialVariant", 1, |s| {
            s.dup(base);
            s.str(&material.variant);
            2
        })
    }
}

pub(super) fn watch(l: L, material: &Material) {
    if let Err(e) = run(l, |t| {
        let s = S(t);
        disconnect(s);
        let target = lookup(s, material);
        if s.kind(target) == T_NIL {
            return;
        }
        let signal = if material.variant.is_empty() {
            target
        } else {
            s.field(target, c"Changed")
        };
        s.str(&material.base);
        s.set(REGISTRY, BASE);
        s.str(&material.variant);
        s.set(REGISTRY, VARIANT);
        connect_signal(s, signal, changed);
        s.set(REGISTRY, CONNECTION);
    }) {
        line(format_args!("material picker signal: {e}"));
    }
}

unsafe extern "C-unwind" fn changed(l: L) -> c_int {
    if !tracked(l) {
        return 0;
    }
    let s = S(l);
    let material = Material {
        base: s.text(s.field(REGISTRY, BASE)).unwrap_or_default(),
        variant: s.text(s.field(REGISTRY, VARIANT)).unwrap_or_default(),
    };
    // A variant can also disappear from MaterialService on reparenting.
    if !material.variant.is_empty()
        && !matches!(
            bytes(s, 1),
            b"Name"
                | b"BaseMaterial"
                | b"ColorMap"
                | b"MetalnessMap"
                | b"NormalMap"
                | b"RoughnessMap"
                | b"MaterialPattern"
                | b"StudsPerTile"
        )
        && s.kind(lookup(s, &material)) != T_NIL
    {
        return 0;
    }
    disconnect(s);
    send(
        0,
        renium_ipc::Message::Generation(Generation::MaterialInvalidated(material)),
    );
    0
}
