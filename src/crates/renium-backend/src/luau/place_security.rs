//! GameSettingsPlugin SecurityController and GameOptionsController place properties.
use super::*;
use renium_ipc::PlaceSecurity;

mod secrets;

pub(super) fn execute(l: L, request: u64, place: u64, op: PlaceSecurity) {
    let mut body = None;
    let mut error = "The active place changed";
    let result = run(l, |t| {
        let s = S(t);
        let game = s.global(c"game");
        if s.number(s.field(game, c"PlaceId")) as u64 != place {
            return;
        }
        let a = api();
        let enabled = |idx| unsafe { (a.toboolean)(t, idx) != 0 };
        match op {
            PlaceSecurity::Read => {
                let http = s.method(s.service(c"HttpService"), c"GetHttpEnabled", 1, |_| 0);
                let free = s.field(s.service(c"AssetService"), c"AllowInsertFreeAssets");
                body = Some(
                    serde_json::json!({
                        "httpEnabled": enabled(http),
                        "AllowInsertFreeAssets": enabled(free),
                    })
                    .to_string(),
                );
                return;
            }
            PlaceSecurity::SetHttpEnabled(on) => {
                s.method(s.service(c"HttpService"), c"SetHttpEnabled", 0, |_| {
                    unsafe { (a.pushboolean)(t, on.into()) };
                    1
                });
            }
            PlaceSecurity::SetInsertFreeAssetsAllowed(on) => {
                let assets = s.service(c"AssetService");
                unsafe { (a.pushboolean)(t, on.into()) };
                s.set(assets, c"AllowInsertFreeAssets");
            }
            PlaceSecurity::StudioCollaboration { drafts, team } => {
                let run = s.service(c"RunService");
                let editing = enabled(s.method(run, c"IsEdit", 1, |_| 0));
                let mut active = in_team(s);
                if drafts.is_some() || team.is_some() {
                    let creator = s.field(game, c"CreatorType");
                    let group = s.text(s.field(creator, c"Name")).as_deref() == Some("Group");
                    let owner = || {
                        let user = s.method(s.service(c"StudioService"), c"GetUserId", 1, |_| 0);
                        s.number(s.field(game, c"CreatorId")) == s.number(user)
                    };
                    if !editing || !(group || owner()) {
                        error = "Cannot edit Collaboration settings";
                        return;
                    }
                    if drafts.is_some() && !active {
                        error = "Team Create must be on to change Drafts Mode";
                        return;
                    }
                }
                s.truncate(run);
                let data = s.service(c"StudioData");
                let key = c"EnableScriptCollabByDefaultOnLoad";
                if let Some(on) = drafts {
                    unsafe { (a.pushboolean)(t, on.into()) };
                    s.set(data, key);
                }
                if let Some(on) = team.filter(|on| *on != active) {
                    let service = s.service(c"CollaboratorsService");
                    s.method(service, c"ToggleTeamCreate", 0, |_| {
                        unsafe { (a.pushboolean)(t, on.into()) };
                        1
                    });
                    active = in_team(s);
                }
                let default = enabled(s.field(data, key));
                let server = active
                    && enabled(
                        s.field(s.service(c"VersionControlService"), c"ScriptCollabEnabled"),
                    );
                body = Some(
                    serde_json::json!({
                        "teamCreateEnabled": active,
                        "draftsModeEnabled": default,
                        "serverDraftsModeEnabled": server,
                    })
                    .to_string(),
                );
                return;
            }
            PlaceSecurity::StudioSecretsRead
            | PlaceSecurity::StudioSecretsWrite { .. }
            | PlaceSecurity::StudioSecretMatches(_) => {
                match secrets::apply(s, &op) {
                    Ok(json) => body = Some(json),
                    Err(detail) => error = detail,
                }
                return;
            }
            PlaceSecurity::StudioUniverseName { universe, ref name } => {
                if s.number(s.field(game, c"GameId")) as u64 != universe {
                    return;
                }
                let publish = s.service(c"StudioPublishService");
                s.method(publish, c"SetUniverseDisplayName", 0, |s| {
                    s.str(name);
                    1
                });
            }
            PlaceSecurity::StudioVoiceVisible => {
                let voice = s.service(c"VoiceChatService");
                let visibility = s.service(c"ServiceVisibilityService");
                s.method(visibility, c"SetServiceVisibilityPreference", 0, |s| {
                    s.dup(voice);
                    unsafe { (a.pushboolean)(t, 1) };
                    2
                });
            }
        }
        body = Some("{}".into());
    });
    match (result, body) {
        (Err(e), _) => fail(request, &e),
        (Ok(()), None) => fail(request, error),
        (Ok(()), Some(body)) => send(
            request,
            renium_ipc::Message::CloudResponse {
                status: 200,
                body: body.as_bytes(),
            },
        ),
    }
}
