//! AvatarSettings/Src/Util/connectPlaceSaveCompleted. Both signals belong
//! to the edit DataModel. Either can arrive first.
use super::*;

const SLOTS: [&CStr; 3] = [
    c"renium.avatarOperation",
    c"renium.avatarFinished",
    c"renium.avatarCancelled",
];
const PLACE: &CStr = c"renium.avatarSavePlace";
const FIRST: &CStr = c"renium.avatarSaveFirst";

fn reset(s: S) {
    for key in [PLACE, FIRST] {
        unsafe { (api().pushnil)(s.0) };
        s.set(REGISTRY, key);
    }
}

fn complete(s: S, finished: bool) {
    let place = s.field(REGISTRY, PLACE);
    if s.kind(place) == T_NIL {
        return;
    }
    let first = s.field(REGISTRY, FIRST);
    if s.kind(first) == T_NIL {
        unsafe { (api().pushboolean)(s.0, c_int::from(finished)) };
        s.set(REGISTRY, FIRST);
        return;
    }
    if (unsafe { (api().toboolean)(s.0, first) } != 0) == finished {
        return;
    }
    reset(s);
    let game = s.global(c"game");
    if s.number(place) != s.number(s.field(game, c"PlaceId"))
        && emulation::flag(
            s.0,
            c"GetFastFlag",
            "AvatarSettingsSaveWarningSkipsNewPlace",
        )
        && emulation::flag(
            s.0,
            c"GetEngineFeature",
            "AvatarSettingsSettlesSameUniverseSaveAs",
        )
    {
        return;
    }
    let id = s.number(s.field(game, c"GameId")) as u64;
    send(
        0,
        renium_ipc::Message::AvatarSettingsState(&format!(r#"{{"placeSaved":{id}}}"#)),
    );
}

unsafe extern "C-unwind" fn operation(l: L) -> c_int {
    let s = S(l);
    let kind = s.text(s.field(1, c"Name"));
    if kind.as_deref() == Some("None") {
        complete(s, false);
    } else {
        reset(s);
        if kind.as_deref() == Some("Save") {
            s.field(s.global(c"game"), c"PlaceId");
            s.set(REGISTRY, PLACE);
        }
    }
    0
}

unsafe extern "C-unwind" fn finished(l: L) -> c_int {
    if unsafe { (api().toboolean)(l, 1) } != 0 {
        complete(S(l), true);
    } else {
        reset(S(l));
    }
    0
}

unsafe extern "C-unwind" fn cancelled(l: L) -> c_int {
    reset(S(l));
    0
}

// Read the input options once per watch, not on every rules change.
const INPUT: &CStr = c"renium.avatarInput";
const FLAGS: [(&str, &str); 7] = [
    ("AvatarSettingsValidateCustomBuildRange", "validateBuild"),
    ("AvatarSettingsRevertInvalidInput", "revertInput"),
    ("AvatarSettingsCapAssetIdInputLength", "capAssetId"),
    ("AvatarSettingsFixEmptyAssetIdErrorMessage", "fixEmptyId"),
    ("AvatarSettingsAllowEmptyBodyParts", "allowEmptyBody"),
    (
        "AvatarSettingsAlignAssetIdInputWithCheckboxOnError",
        "alignAssetId",
    ),
    ("AvatarSettingsShowAssetIdSwapMessage", "showSwap"),
];

pub(super) fn input_flags(l: L, state: &mut serde_json::Value) {
    let s = S(l);
    let mut bits = s.number(s.field(REGISTRY, INPUT)) as i64;
    s.pop(1);
    // The rules bridge defines WriteOverrides before the first loaded snapshot.
    if bits < 0 {
        bits = 0;
        for (i, (name, key)) in FLAGS.into_iter().enumerate() {
            define_flag(l, name);
            if emulation::flag(l, c"GetFastFlag", name)
                && (key != "allowEmptyBody"
                    || (emulation::flag(l, c"GetFastFlag", "AvatarSettingsWriteOverrides")
                        && emulation::flag(l, c"GetEngineFeature", "AvatarSettingsApiCleanup")))
            {
                bits |= 1 << i;
            }
        }
        s.int(bits);
        s.set(REGISTRY, INPUT);
    }
    for (i, (_, key)) in FLAGS.into_iter().enumerate() {
        if bits & (1 << i) != 0
            && (key != "validateBuild" || state["AvatarBodyRules.BuildMode"] == "CustomBuild")
        {
            state[key] = true.into();
        }
    }
}

pub(super) fn watch(l: L, open: bool) {
    if open {
        define_flag(l, "AvatarSettingsWarnOnPlaceSave");
    }
    let enabled = open && emulation::flag(l, c"GetFastFlag", "AvatarSettingsWarnOnPlaceSave");
    if enabled {
        define_flag(l, "AvatarSettingsSaveWarningSkipsNewPlace");
    }
    let _ = run(l, |t| {
        let s = S(t);
        s.int(if open { -1 } else { 0 });
        s.set(REGISTRY, INPUT);
        emulation::disconnect(s, &SLOTS);
        reset(s);
        if !enabled {
            return;
        }
        let mediator = s.method(s.global(c"plugin"), c"GetPluginComponent", 1, |s| {
            s.str("PublishMediator");
            1
        });
        let service = s.service(c"StudioPublishService");
        for (slot, (owner, key, callback)) in SLOTS.into_iter().zip([
            (mediator, c"OperationInProgressChanged", operation as CFn),
            (service, c"GamePublishFinished", finished),
            (service, c"GamePublishCancelled", cancelled),
        ]) {
            connect_signal(s, s.field(owner, key), callback);
            s.set(REGISTRY, slot);
        }
    });
}
