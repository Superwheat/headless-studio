//! SocialPresence signals that are only needed while Live Collaborators is open.
use super::*;
use renium_ipc::{Message, TeamCommand, TeamStatus};

const WATCH: &CStr = c"renium.editorWatch";

const SIGNALS: [&CStr; 2] = [c"renium.editorStatus", c"renium.highlights"];
const NAMES: &CStr = c"renium.editorNames";

unsafe extern "C-unwind" fn status(_: L) -> c_int {
    // Use the same snapshot as the ribbon, including idle state and colors.
    submit(
        0,
        Job::Lua {
            name: "collaborators",
            args: "{}".into(),
            raw: Raw(Vec::new()),
        },
    );
    0
}

unsafe extern "C-unwind" fn changed(l: L) -> c_int {
    execute(l, 0, TeamCommand::Inspect);
    0
}

fn notify(s: S, request: u64, event: TeamStatus) {
    let watch = s.number(s.field(REGISTRY, WATCH)) as u64;
    if watch != 0 {
        send(request, Message::TeamStatus(watch, event));
    }
}

unsafe extern "C-unwind" fn highlights(l: L) -> c_int {
    let enabled = unsafe { (api().toboolean)(l, 1) != 0 };
    notify(S(l), 0, TeamStatus::Highlights(enabled));
    0
}

fn clear_names(s: S) {
    let old = s.field(REGISTRY, NAMES);
    if s.kind(old) != T_NIL {
        for i in 1..=unsafe { (api().objlen)(s.0, old) } {
            unsafe { (api().rawgeti)(s.0, old, i) };
            s.method(s.top(), c"Disconnect", 0, |_| 0);
            s.pop(1);
        }
        unsafe { (api().pushnil)(s.0) };
        s.set(REGISTRY, NAMES);
    }
    s.pop(1);
}

fn inspect(s: S, service: c_int, request: u64) {
    clear_names(s);
    let flag = s.method(service, c"GetSelectionHighlightsEnabled", 1, |_| 0);
    let highlights = unsafe { (api().toboolean)(s.0, flag) != 0 };
    let list = s.method(service, c"GetCollaboratorsList", 1, |_| 0);
    let scripts = s.service(c"ScriptRegistrationService");
    unsafe { (api().createtable)(s.0, 0, 0) };
    let connections = s.top();
    s.dup(connections);
    s.set(REGISTRY, NAMES);
    let mut documents = Vec::new();
    for i in 1..=unsafe { (api().objlen)(s.0, list) } {
        s.truncate(connections);
        unsafe { (api().rawgeti)(s.0, list, i) };
        let c = s.top();
        let kind = s.field(c, c"Status");
        if !matches!(
            s.text(s.field(kind, c"Name")).as_deref(),
            Some("Scripting" | "PrivateScripting")
        ) {
            continue;
        }
        let guid = s.field(c, c"CurDocGUID");
        if s.kind(guid) == T_NIL {
            continue;
        }
        let source = s.method(scripts, c"GetSourceContainerByScriptGuid", 1, |s| {
            s.dup(guid);
            1
        });
        if s.kind(source) == T_NIL {
            continue;
        }
        let id = s.number(s.field(c, c"UserId")) as u64;
        let name = s.text(s.field(source, c"Name")).unwrap_or_default();
        documents.push((id, name));
        let signal = s.method(source, c"GetPropertyChangedSignal", 1, |s| {
            s.str("Name");
            1
        });
        s.int(documents.len() as i64);
        connect_signal(s, signal, changed);
        unsafe { (api().rawset)(s.0, connections) };
    }
    let local = s.number(s.method(s.service(c"StudioService"), c"GetUserId", 1, |_| 0)) as u64;
    notify(
        s,
        request,
        TeamStatus::Editors {
            local,
            highlights,
            documents,
        },
    );
}

pub(super) fn execute(l: L, request: u64, action: TeamCommand) {
    if let Err(e) = run(l, |t| {
        let s = S(t);
        let service = s.service(c"CollaboratorsService");
        match action {
            TeamCommand::Watch(token) => {
                s.int(token as i64);
                s.set(REGISTRY, WATCH);
                emulation::disconnect(s, &SIGNALS);
                clear_names(s);
                if token != 0 {
                    connect_signal(
                        s,
                        s.field(service, c"CollaboratorStatusUpdatedSignal"),
                        status,
                    );
                    s.set(REGISTRY, SIGNALS[0]);
                    connect_signal(
                        s,
                        s.field(service, c"ToggleSelectionHighlightsSignal"),
                        highlights,
                    );
                    s.set(REGISTRY, SIGNALS[1]);
                }
            }
            TeamCommand::Jump(id) => {
                s.method(service, c"RequestFlyToCollaborator", 0, |s| {
                    s.int(id as i64);
                    1
                });
                notify(s, request, TeamStatus::Jumped(id));
            }
            TeamCommand::Highlights(enabled) => {
                s.method(service, c"ToggleSelectionHighlights", 0, |s| {
                    unsafe { (api().pushboolean)(s.0, c_int::from(enabled)) };
                    1
                });
            }
            TeamCommand::Inspect => {
                if s.kind(s.field(REGISTRY, SIGNALS[0])) != T_NIL {
                    inspect(s, service, request);
                }
            }
        }
    }) {
        fail(request, &e);
    }
}
