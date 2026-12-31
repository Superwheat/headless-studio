//! DeviceEmulator/Bin/loader and the Graphics, Network and MultiTouch panes.
use super::*;
use renium_ipc::emulation::{DeviceEdit, DeviceState};

const SLOTS: [&CStr; 3] = [
    c"renium.graphicsQuality",
    c"renium.savedQuality",
    c"renium.replicationLag",
];

unsafe extern "C-unwind" fn changed(l: L) -> c_int {
    let s = S(l);
    if s.kind(s.field(REGISTRY, SLOTS[0])) != T_NIL {
        execute(l, 0, DeviceEdit::Read);
    }
    0
}

pub(super) fn available(l: L, initialize: bool) -> bool {
    let allowed = internal_tool_allowed(l, "DeviceEmulatorPluginBasedUi", initialize);
    if initialize
        && allowed
        && gestures(l)
        && let Err(e) = run(l, |t| multitouch::mount(S(t)))
    {
        fail(0, &e);
    }
    allowed
}

fn gestures(l: L) -> bool {
    flag(l, c"GetFastFlag", "StudioEnableMultiTouchGestureEmulation")
        && flag(l, c"GetFastFlag", "StudioUnlockMouseWhenEmulating")
}

pub(super) fn execute(l: L, request: u64, edit: DeviceEdit) {
    if !available(l, false) {
        return;
    }
    if let DeviceEdit::Close = edit {
        let _ = run(l, |t| disconnect(S(t), &SLOTS));
        return;
    }
    let touch = gestures(l);
    let mut state = DeviceState::default();
    let result = run(l, |t| {
        let s = S(t);
        s.global(c"UserSettings");
        unsafe { (api().call)(t, 0, 1) };
        let user = s.method(s.top(), c"GetService", 1, |s| {
            s.str("UserGameSettings");
            1
        });
        s.global(c"settings");
        unsafe { (api().call)(t, 0, 1) };
        let settings = s.top();
        let rendering = s.field(settings, c"Rendering");
        let network = s.field(settings, c"Network");
        let maximum = s.method(rendering, c"GetMaxQualityLevel", 1, |_| 0);
        state.maximum = (s.number(maximum) - 1.) as u8;
        if let DeviceEdit::Quality(level) = edit {
            let value = level.min(state.maximum);
            s.num(value.into());
            s.set(user, c"GraphicsQualityLevel");
            s.num(value.into());
            s.set(rendering, c"QualityLevel");
        }
        if let DeviceEdit::Lag(seconds) = edit {
            s.num(seconds);
            s.set(network, c"IncomingReplicationLag");
        }
        if touch {
            let service = s.service(c"StudioDeviceEmulatorService");
            if let DeviceEdit::MultiTouch(on) = edit {
                unsafe { (api().pushboolean)(t, c_int::from(on)) };
                s.set(service, c"IsMultiTouchEmulationOn");
            }
            let on = s.field(service, c"IsMultiTouchEmulationOn");
            state.touch = Some(unsafe { (api().toboolean)(t, on) != 0 });
        }
        state.quality = s.number(s.field(user, c"GraphicsQualityLevel")) as u8;
        state.lag = s.number(s.field(network, c"IncomingReplicationLag"));
        if matches!(edit, DeviceEdit::Read) && s.kind(s.field(REGISTRY, SLOTS[0])) == T_NIL {
            s.truncate(network);
            for (slot, (owner, key)) in SLOTS.into_iter().zip([
                (user, "GraphicsQualityLevel"),
                (user, "SavedQualityLevel"),
                (network, "IncomingReplicationLag"),
            ]) {
                watch_property(s, owner, key, changed);
                s.set(REGISTRY, slot);
                s.truncate(network);
            }
        }
    });
    match result {
        Ok(()) => emit(request, Update::DeviceEmulator(state)),
        Err(e) => fail(request, &e),
    }
}
