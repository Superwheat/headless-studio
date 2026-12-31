//! PreviewTopBarWrapper and InstanceSelector. The picker owns one short-lived
//! SelectionChanged connection. Only confirmed items enter the preview cache.
use super::*;

pub(super) const CONNECTION: &CStr = c"renium.fittingPicker";

pub(super) fn watch(s: S, active: bool) {
    emulation::disconnect(s, &[CONNECTION]);
    if active && s.kind(s.field(REGISTRY, STATE)) == T_TABLE {
        set_selection(s, s.field(REGISTRY, c"renium.objs"), &[]);
        connect(s, s.service(c"Selection"), c"SelectionChanged", picked);
        s.set(REGISTRY, CONNECTION);
    }
}

unsafe extern "C-unwind" fn picked(l: L) -> c_int {
    let s = S(l);
    if s.kind(s.field(REGISTRY, CONNECTION)) == T_NIL {
        return 0;
    }
    let list = s.method(s.service(c"Selection"), c"Get", 1, |_| 0);
    unsafe { (api().rawgeti)(l, list, 1) };
    if s.kind(-1) == T_NIL {
        return 0;
    }
    let item = s.top();
    emulation::disconnect(s, &[CONNECTION]);
    let state = s.field(REGISTRY, STATE);
    let request = s.number(s.field(state, c"request")) as u64;
    let folder = is_a(s, item, "Folder");
    let valid = folder || tab(s, state, item).is_some();
    s.truncate(state);
    let choice = valid.then(|| {
        (
            id_of(s, item),
            s.text(s.field(item, c"Name")).unwrap(),
            folder,
        )
    });
    send(request, Message::AccessoryFitState(Update::Picked(choice)));
    0
}

fn legacy_part(s: S, part: c_int) -> bool {
    is_a(s, part, "Part") && s.kind(by_class(s, part, "SpecialMesh")) != T_NIL
}

// ItemCharacteristics.isFullyCagedCharacter delegates to isAvatar. The clothing
// test needs a recursive WrapLayer, which itself qualifies as an outer cage.
fn tab(s: S, state: c_int, item: c_int) -> Option<usize> {
    let ancestor = s.method(item, c"FindFirstAncestor", 1, |s| {
        s.str("LayeredClothingEditorPreview");
        1
    });
    if s.kind(ancestor) != T_NIL {
        return None;
    }
    for key in [c"handle", c"model"] {
        s.global(c"rawequal");
        s.dup(item);
        s.field(state, key);
        unsafe { (api().call)(s.0, 2, 1) };
        let excluded = unsafe { (api().toboolean)(s.0, -1) } != 0;
        s.pop(1);
        if excluded {
            return None;
        }
    }
    if is_a(s, item, "AnimationClip") {
        return Some(2);
    }
    let mut clothing = legacy_part(s, item);
    let model = is_a(s, item, "Model");
    if model || is_a(s, item, "Accessory") {
        let humanoid = find(s, item, "Humanoid");
        let rig = model && is_a(s, humanoid, "Humanoid");
        let mut avatar = false;
        each(s, s.method(item, c"GetChildren", 1, |_| 0), |part| {
            clothing |= legacy_part(s, part);
            if rig && !avatar && is_a(s, part, "MeshPart") {
                let limb = s.method(humanoid, c"GetLimb", 1, |s| {
                    s.dup(part);
                    1
                });
                avatar = s.text(s.field(limb, c"Name")).as_deref() != Some("Unknown");
            }
        });
        if avatar {
            return Some(0);
        }
    } else if is_a(s, item, "MeshPart") {
        clothing = s.kind(by_class(s, item, "WrapTarget")) == T_NIL;
    }
    (clothing
        && s.kind(s.method(item, c"FindFirstChildWhichIsA", 1, |s| {
            s.str("WrapLayer");
            unsafe { (api().pushboolean)(s.0, 1) };
            2
        })) != T_NIL)
        .then_some(1)
}

pub(super) fn add(s: S, id: u64) {
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) != T_TABLE {
        return;
    }
    let request = s.number(s.field(state, c"request")) as u64;
    let custom = s.field(state, c"custom");
    let catalog = s.field(state, c"catalog");
    let mut count = unsafe { (api().objlen)(s.0, custom) };
    let mut tabs = Box::<renium_ipc::AccessoryCatalog>::default();
    // Walk only folders, in GetChildren order. Keep the VM stack bounded even
    // when the user has nested many folders.
    unsafe { (api().createtable)(s.0, 1, 0) };
    let work = s.top();
    let mut n = 1;
    let objs = s.field(REGISTRY, c"renium.objs");
    s.int(1);
    instance_with(s, objs, id);
    unsafe { (api().rawset)(s.0, work) };
    while n > 0 {
        s.truncate(work);
        unsafe { (api().rawgeti)(s.0, work, n) };
        n -= 1;
        let item = s.top();
        if is_a(s, item, "Folder") {
            let kids = s.method(item, c"GetChildren", 1, |_| 0);
            for i in (1..=unsafe { (api().objlen)(s.0, kids) }).rev() {
                n += 1;
                s.int(n.into());
                unsafe {
                    (api().rawgeti)(s.0, kids, i);
                    (api().rawset)(s.0, work);
                }
            }
        } else if let Some(tab) = tab(s, state, item) {
            s.truncate(item);
            s.int((count + 1).into());
            if s.kind(s.method(item, c"Clone", 1, |_| 0)) != T_NIL {
                unsafe { (api().rawset)(s.0, custom) };
                count += 1;
                // Session-local ID. The slot stays exact in a Luau number.
                let id = (1_u64 << 52) + count as u64;
                s.int(id as i64);
                let name = s.text(s.field(item, c"Name")).unwrap();
                unsafe { (api().rawset)(s.0, catalog) };
                tabs[tab].push((id, name));
            }
        }
    }
    if tabs.iter().any(|tab| !tab.is_empty()) {
        send(request, Message::AccessoryFitState(Update::Custom(tabs)));
        preview::refresh(s, state);
    }
}
