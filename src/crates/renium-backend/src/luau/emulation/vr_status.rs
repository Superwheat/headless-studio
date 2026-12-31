//! VRStatus/MainPlugin.didMount. UserGameSettings owns the preference,
//! while VRService names the hardware independently of that preference.
use super::*;

const SLOTS: [&CStr; 2] = [c"renium.vrDevice", c"renium.vrEnabled"];

fn read(s: S, subscribe: bool) {
    let vr = s.service(c"VRService");
    s.global(c"UserSettings");
    unsafe { (api().call)(s.0, 0, 1) };
    let user = s.method(s.top(), c"GetService", 1, |s| {
        s.str("UserGameSettings");
        1
    });
    if subscribe {
        disconnect(s, &SLOTS);
        for (slot, (owner, key)) in SLOTS
            .into_iter()
            .zip([(vr, "VRDeviceName"), (user, "VREnabled")])
        {
            watch_property(s, owner, key, changed);
            s.set(REGISTRY, slot);
        }
    }
    let device = s.text(s.field(vr, c"VRDeviceName")).unwrap_or_default();
    let enabled = unsafe { (api().toboolean)(s.0, s.field(user, c"VREnabled")) != 0 };
    emit(0, Update::VrStatus { device, enabled });
}

unsafe extern "C-unwind" fn changed(l: L) -> c_int {
    read(S(l), false);
    0
}

pub(super) fn mount(l: L) {
    if plugin_flag(l, "EnableVRStatus") {
        let _ = run(l, |t| read(S(t), true));
    }
}
