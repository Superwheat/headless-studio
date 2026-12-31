//! AvatarCompatibilityPreviewer/Src/Util/TestInExperienceUtil.
use super::avatar::*;
use super::*;
use renium_ipc::Message;

// Avatar Settings has distinct backup tags and a separate reset path.
const AVATAR: &str = "RBX_AvatarPreviewer_TestingAvatar";
const ANIMATE: &str = "RBX_AvatarPreviewer_TestingAnimateScript";
const BACKUP: &str = "RBX_AvatarPreview_TestingBackup";
const ENABLED: &str = "RBX_AvatarPreview_WasEnabled";

fn flag(s: S, item: c_int, key: &str) -> bool {
    let result = s.method(item, c"GetAttribute", 1, |s| {
        s.str(key);
        1
    });
    let enabled = unsafe { (api().toboolean)(s.0, result) } != 0;
    s.pop(1);
    enabled
}

fn mark(s: S, item: c_int, key: &str, value: Option<bool>) {
    s.method(item, c"SetAttribute", 0, |s| {
        s.str(key);
        unsafe {
            match value {
                Some(on) => (api().pushboolean)(s.0, on.into()),
                None => (api().pushnil)(s.0),
            }
        }
        2
    });
}

fn set_bool(s: S, item: c_int, key: &CStr, value: bool) {
    unsafe { (api().pushboolean)(s.0, value.into()) };
    s.set(item, key);
}

fn reset(s: S, container: c_int, tag: &str, backup: &str, original: &str) {
    let base = s.top();
    each(s, s.method(container, c"GetChildren", 1, |_| 0), |child| {
        if flag(s, child, tag) {
            s.method(child, c"Destroy", 0, |_| 0);
        } else if s.text(s.field(child, c"Name")).as_deref() == Some(backup)
            && (tag != ANIMATE || is_a(s, child, "LocalScript"))
            && flag(s, child, BACKUP)
        {
            s.str(original);
            s.set(child, c"Name");
            mark(s, child, BACKUP, None);
            if tag == ANIMATE {
                let enabled = flag(s, child, ENABLED);
                mark(s, child, ENABLED, None);
                if enabled {
                    set_bool(s, child, c"Enabled", true);
                }
            }
        }
    });
    s.truncate(base);
}

fn replace(s: S, container: c_int, item: c_int, name: &str, backup: &str, tag: &str) {
    let base = s.top();
    let old = find(s, container, name);
    if s.kind(old) != T_NIL && (tag != ANIMATE || is_a(s, old, "LocalScript")) {
        s.str(backup);
        s.set(old, c"Name");
        mark(s, old, BACKUP, Some(true));
        if tag == ANIMATE {
            let enabled = unsafe { (api().toboolean)(s.0, s.field(old, c"Enabled")) } != 0;
            mark(s, old, ENABLED, Some(enabled));
            set_bool(s, old, c"Enabled", false);
        }
    }
    mark(s, item, tag, Some(true));
    s.str(name);
    s.set(item, c"Name");
    parent(s, item, container);
    s.truncate(base);
}

// cloneWithAccessories: include non-archivable equipped accessories. Restore
// every original flag before propagating even a failed Clone.
fn clone_avatar(s: S, source: c_int) -> c_int {
    unsafe { (api().createtable)(s.0, 0, 0) };
    let changed = s.top();
    let mut count = 0;
    let mut include = |item| {
        if unsafe { (api().toboolean)(s.0, s.field(item, c"Archivable")) } == 0 {
            count += 1;
            s.int(count);
            s.dup(item);
            unsafe { (api().rawset)(s.0, changed) };
            set_bool(s, item, c"Archivable", true);
        }
        s.pop(1);
    };
    include(source);
    each(s, s.method(source, c"GetChildren", 1, |_| 0), |child| {
        if is_a(s, child, "Accessory") {
            include(child);
        }
    });
    s.truncate(changed);
    s.global(c"pcall");
    s.field(source, c"Clone");
    s.dup(source);
    unsafe { (api().call)(s.0, 2, 2) };
    let copy = s.top();
    each(s, s.dup(changed), |child| {
        set_bool(s, child, c"Archivable", false)
    });
    s.pop(1);
    if unsafe { (api().toboolean)(s.0, copy - 1) } == 0 {
        raise(s, &s.text(copy).unwrap_or_default());
    }
    copy
}

fn prepare(s: S, avatar: Option<u64>) {
    let starter = s.service(c"StarterPlayer");
    let scripts = by_class(s, starter, "StarterCharacterScripts");
    reset(
        s,
        starter,
        AVATAR,
        "StarterCharacter_Backup",
        "StarterCharacter",
    );
    if s.kind(scripts) != T_NIL {
        reset(s, scripts, ANIMATE, "Animate_Backup", "Animate");
    }
    let Some(id) = avatar else { return };
    let source = instance_with(s, s.field(REGISTRY, c"renium.objs"), id);
    let copy = clone_avatar(s, source);
    // The selected avatar supplies both the preview and world model. Clone
    // already preserves WalkSpeed, jump settings and both display distances.
    replace(
        s,
        starter,
        copy,
        "StarterCharacter",
        "StarterCharacter_Backup",
        AVATAR,
    );
    let animate = find(s, source, "Animate");
    if s.kind(scripts) != T_NIL && s.kind(animate) != T_NIL {
        let copy = s.method(animate, c"Clone", 1, |_| 0);
        replace(s, scripts, copy, "Animate", "Animate_Backup", ANIMATE);
    }
}

pub(super) fn handle(l: L, request: u64, avatar: Option<u64>) {
    match run(l, |t| prepare(S(t), avatar)) {
        Ok(()) if avatar.is_some() => send(request, Message::AvatarSetupTestReady),
        Ok(()) => {}
        Err(e) => {
            if avatar.is_some() {
                let _ = run(l, |t| prepare(S(t), None));
            }
            fail(request, &e);
        }
    }
}
