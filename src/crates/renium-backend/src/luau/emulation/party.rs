//! PartyEmulator/Src/Util/DmBridge and Contexts/PartyContext. All mutations belong
//! to the edit DataModel that calls StudioTestService:ExecuteMultiplayerTestAsync.
use super::*;
use renium_ipc::emulation::{PartyAction, PartyConfig};

pub(super) fn available(l: L) -> bool {
    flag(l, c"GetEngineFeature", "EnablePartyEmulatorService")
}

pub(super) fn execute(l: L, request: u64, action: &PartyAction) {
    if !available(l) {
        return;
    }
    if let Err(e) = run(l, |t| {
        let s = S(t);
        let service = s.service(c"PartyEmulatorService");
        let key = c"renium.partyListener";
        match action {
            PartyAction::Close => disconnect(s, &[key]),
            PartyAction::PlayerCount(count) => {
                if s.kind(s.field(REGISTRY, key)) == T_NIL {
                    connect(s, service, c"ConfigurationChanged", changed);
                    s.set(REGISTRY, key);
                }
                s.method(service, c"OnTestPlayerCountChanged", 0, |s| {
                    s.int((*count).into());
                    1
                });
                let config = s.method(service, c"GetEmulatedPartyConfiguration", 1, |_| 0);
                emit(request, Update::Party(read(s, config)));
            }
            PartyAction::Enable(enabled) => {
                s.method(service, c"SetIsEmulationEnabled", 0, |s| {
                    unsafe { (api().pushboolean)(s.0, c_int::from(*enabled)) };
                    1
                });
            }
            PartyAction::Create => {
                s.method(service, c"CreateNewParty", 0, |_| 0);
            }
            PartyAction::Delete(id) => {
                s.method(service, c"DeleteParty", 0, |s| {
                    s.str(id);
                    1
                });
            }
            PartyAction::Assign(user, id) => {
                s.method(service, c"SetPlayerPartyId", 0, |s| {
                    s.int(*user);
                    s.str(id);
                    2
                });
            }
        }
    }) {
        fail(request, &e);
    }
}

unsafe extern "C-unwind" fn changed(l: L) -> c_int {
    emit(0, Update::Party(read(S(l), 1)));
    0
}

fn read(s: S, config: c_int) -> PartyConfig {
    let mut state = PartyConfig::default();
    if s.kind(config) != T_TABLE {
        return state;
    }
    let a = api();
    state.enabled = unsafe { (a.toboolean)(s.0, s.field(config, c"isEmulationEnabled")) != 0 };
    state.count = s.number(s.field(config, c"configuredPlayerCount")) as u8;
    let parties = s.field(config, c"parties");
    if s.kind(parties) == T_TABLE {
        unsafe { (a.pushnil)(s.0) };
        while unsafe { (a.next)(s.0, parties) } != 0 {
            let list = s.top();
            if let Some(id) = s.text(list - 1)
                && s.kind(list) == T_TABLE
                && id != "UNASSIGNED"
            {
                let len = unsafe { (a.objlen)(s.0, list) };
                let mut players = Vec::with_capacity(len as usize);
                for i in 1..=len {
                    unsafe { (a.rawgeti)(s.0, list, i) };
                    players.push(s.number(s.top()) as i64);
                    s.pop(1);
                }
                state.parties.push((id, players));
            }
            s.pop(1);
        }
    }
    state.parties.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let mappings = s.field(config, c"playerMappings");
    if s.kind(mappings) == T_TABLE {
        for index in 1..=state.count {
            let user = -i64::from(index);
            let id = with_cstr(&user.to_string(), |key| s.text(s.field(mappings, key)));
            if id.as_deref() == Some("") {
                state.unassigned.push(user);
            }
            s.pop(1);
        }
    }
    state
}
