//! PublishPlaceAs. The confirmed target determines StudioPublishService's call shape.
use super::*;
use renium_ipc::{PublishAs, PublishFailure, PublishTarget};

const REQUEST: &CStr = c"renium.createPlace";
const SLOTS: [&CStr; 2] = [c"renium.publishFinished", c"renium.publishCancelled"];

fn done(s: S, failure: PublishFailure, universe_id: u64, message: &str) {
    let request = s.number(s.field(REGISTRY, REQUEST)) as u64;
    emulation::disconnect(s, &SLOTS);
    unsafe { (api().pushnil)(s.0) };
    s.set(REGISTRY, REQUEST);
    uploaded(request, failure, universe_id, message.to_owned());
}

unsafe extern "C-unwind" fn finished(l: L) -> c_int {
    let s = S(l);
    let failure = if unsafe { (api().toboolean)(l, 1) } != 0 {
        PublishFailure::None
    } else if s.kind(4) == T_USERDATA
        && s.text(s.field(4, c"Name")).as_deref() == Some("TeamCreateConflict")
    {
        PublishFailure::TeamCreateConflict
    } else {
        PublishFailure::Other
    };
    done(
        s,
        failure,
        s.number(2) as u64,
        &s.text(3).unwrap_or_default(),
    );
    0
}

unsafe extern "C-unwind" fn cancelled(l: L) -> c_int {
    done(S(l), PublishFailure::Cancelled, 0, "");
    0
}

pub(super) fn upload(l: L, request: u64, target: PublishAs) {
    if let Err(e) = run(l, |t| {
        let s = S(t);
        s.int(request as i64);
        s.set(REGISTRY, REQUEST);
        let service = s.service(c"StudioPublishService");
        let first = target.universe == 0;
        let team_info = |team: bool| {
            s.method(service, c"SetTeamCreateOnPublishInfo", 0, |s| {
                unsafe { (api().pushboolean)(s.0, c_int::from(team)) };
                s.str(if first { &target.name } else { "" });
                2
            });
        };
        let names = |place: &str| {
            s.method(service, c"SetUploadNames", 0, |s| {
                s.str(place);
                s.str(&target.name);
                2
            });
        };
        let (place, creator, retry) = match &target.target {
            PublishTarget::New {
                creator,
                team_create,
            } => {
                team_info(first && *team_create);
                names(if first { &target.name } else { "New Place" });
                (0, *creator, None)
            }
            PublishTarget::Existing { place, name, retry } => {
                if retry.is_none() {
                    team_info(false);
                }
                names(name);
                (*place, 0, *retry)
            }
            PublishTarget::Retry { place } => (*place, 0, None),
        };
        connect_signal(s, s.field(service, c"GamePublishFinished"), finished);
        s.set(REGISTRY, SLOTS[0]);
        connect_signal(s, s.field(service, c"GamePublishCancelled"), cancelled);
        s.set(REGISTRY, SLOTS[1]);
        s.method(service, c"PublishAs", 0, |s| {
            s.int(target.universe as i64);
            s.int(place as i64);
            s.int(creator as i64);
            unsafe {
                (api().pushboolean)(s.0, c_int::from(target.publish));
                (api().pushnil)(s.0);
                if let Some(retry) = retry {
                    (api().pushboolean)(s.0, c_int::from(retry));
                    return 6;
                }
            }
            5
        });
    }) {
        let _ = run(l, |t| done(S(t), PublishFailure::Other, 0, &e));
    }
}
