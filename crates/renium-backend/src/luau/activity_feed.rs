//! ActivityHistoryClient.activityFeedRTEEffect. Only a visible feed owns a subscription.
use super::*;

const CONNECTION: &CStr = c"renium.activityEvents";
const UNIVERSE: &CStr = c"renium.activityUniverse";

unsafe extern "C-unwind" fn received(l: L) -> c_int {
    if let Some(json) = S(l).text(1) {
        send(0, renium_ipc::Message::ActivityEvent(&json));
    }
    0
}

unsafe extern "C-unwind" fn subscribed(l: L) -> c_int {
    let s = S(l);
    let id = s.number(1);
    // The panel may have closed while SubscribeEventNotificationsAsync yielded.
    if id == 0. || unsafe { (api().toboolean)(l, 3) } == 0 {
        return 0;
    }
    if s.number(s.field(REGISTRY, UNIVERSE)) != id {
        avatar::service_call(
            s,
            0,
            2,
            2,
            c"UnsubscribeEventNotificationsAsync",
            &[1],
            subscribed,
        );
    } else if s.kind(s.field(REGISTRY, CONNECTION)) == T_NIL {
        connect_signal(s, s.field(2, c"EventNotificationReceived"), received);
        s.set(REGISTRY, CONNECTION);
    }
    0
}

// LinkerFunction #1. Query only package links, in descendant order, on activation.
pub(super) fn link(l: L, request: u64, event: u64, key: &str) {
    let mut id = None;
    let result = run(l, |t| {
        let s = S(t);
        if event == 145 {
            let lookup = s.service(c"UniqueIdLookupService");
            let item = s.method(lookup, c"GetInstanceByRfc4122String", 1, |s| {
                s.str(key);
                1
            });
            if s.kind(item) == T_USERDATA {
                id = Some(id_of(s, item));
            }
        } else if event == 124 {
            // App #5 uses GuiService for PackagePublish (no missing-link dialog).
            let (scheme, key) = key
                .strip_prefix("packageversion://")
                .map_or(("packageexplorer", key), |id| ("packageversion", id));
            if let Ok(id) = key.parse::<u64>() {
                let uri = format!("{scheme}://{id}");
                s.method(s.service(c"GuiService"), c"OpenBrowserWindow", 0, |s| {
                    s.str(&uri);
                    1
                });
            }
        } else if matches!(event, 125..=127) {
            let uri = format!("rbxassetid://{key}");
            let links = s.method(s.global(c"game"), c"QueryDescendants", 1, |s| {
                s.str("PackageLink");
                1
            });
            for i in 1..=unsafe { (api().objlen)(t, links) } {
                unsafe { (api().rawgeti)(t, links, i) };
                let link = s.top();
                if bytes(s, s.field(link, c"PackageId")) == uri.as_bytes() {
                    id = Some(id_of(s, s.field(link, c"Parent")));
                    break;
                }
                s.truncate(links);
            }
        }
    });
    match result {
        Ok(()) => send(request, renium_ipc::Message::ActivityTarget(event, id)),
        Err(e) => fail(request, &e),
    }
}

pub(super) fn watch(l: L, universe: u64, open: bool) {
    // An unavailable manager leaves ordinary HTTP paging intact.
    let _ = run(l, |t| {
        let s = S(t);
        let id = if open { universe } else { 0 };
        s.int(id as i64);
        s.set(REGISTRY, UNIVERSE);
        if !open && s.kind(s.field(REGISTRY, CONNECTION)) == T_NIL {
            return;
        }
        emulation::disconnect(s, &[CONNECTION]);
        let manager = s.method(s.global(c"plugin"), c"GetPluginComponent", 1, |s| {
            s.str("ActivityHistoryManager");
            1
        });
        let method = if open {
            c"SubscribeEventNotificationsAsync"
        } else {
            c"UnsubscribeEventNotificationsAsync"
        };
        avatar::service_call(
            s,
            id,
            manager,
            manager,
            method,
            &[s.int(universe as i64)],
            subscribed,
        );
    });
}
