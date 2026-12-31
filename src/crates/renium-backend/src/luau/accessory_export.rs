//! InternalAvatarTools/Src/Functions. Inspect the live selection before publishing
//! anything. Export reads the selection again when the user confirms the prompt.
use super::avatar::service_call;
use super::*;
use renium_ipc::{AccessoryExport, Message};

pub(super) fn handle(l: L, request: u64, action: AccessoryExport) {
    let allowed = internal_tool_allowed(
        l,
        "DebugAvatarInternalToolsPlugin",
        action == AccessoryExport::CheckAccess,
    );
    if !allowed || action == AccessoryExport::CheckAccess {
        return send(request, Message::AccessoryExportAllowed(allowed));
    }
    if let Err(e) = run(l, |t| {
        let s = S(t);
        let selection = s.service(c"Selection");
        let items = s.method(selection, c"Get", 1, |_| 0);
        let count = unsafe { (api().objlen)(t, items) };
        if action == AccessoryExport::Start {
            for i in 1..=count {
                unsafe { (api().rawgeti)(t, items, i) };
                let accessory = s.method(s.top(), c"IsA", 1, |s| {
                    s.str("Accessory");
                    1
                });
                if unsafe { (api().toboolean)(t, accessory) } == 0 {
                    return send(request, Message::ConfirmNonAccessoryExport);
                }
                s.truncate(items);
            }
        }

        publish_next(s, request, items);
    }) {
        fail(request, &e);
    }
}

// Both engine calls may yield. Keep the original Selection:Get() array on
// the suspended task, so changing Selection for a save cannot reorder it.
fn publish_next(s: S, request: u64, items: c_int) {
    let next = s.number(s.field(items, c"index")) as c_int + 1;
    if next > unsafe { (api().objlen)(s.0, items) } {
        return;
    }
    s.truncate(items);
    s.int(next.into());
    s.set(items, c"index");
    unsafe { (api().rawgeti)(s.0, items, next) };
    let item = s.top();
    service_call(
        s,
        request,
        items,
        s.service(c"PublishService"),
        c"PublishDescendantAssets",
        &[item],
        after::<false>,
    );
}

unsafe extern "C-unwind" fn after<const SAVED: bool>(l: L) -> c_int {
    let s = S(l);
    let request = s.number(1) as u64;
    if unsafe { (api().toboolean)(l, 3) } == 0 {
        fail(request, &s.text(4).unwrap_or_default());
    } else if SAVED {
        publish_next(s, request, 2);
    } else {
        s.truncate(2);
        let i = s.number(s.field(2, c"index")) as c_int;
        unsafe { (api().rawgeti)(l, 2, i) };
        let item = s.top();
        s.method(s.service(c"Selection"), c"Set", 0, |s| {
            unsafe { (api().createtable)(l, 1, 0) };
            let single = s.top();
            s.int(1);
            s.dup(item);
            unsafe { (api().rawset)(l, single) };
            1
        });
        s.truncate(item);
        service_call(
            s,
            request,
            2,
            s.global(c"plugin"),
            c"PromptSaveSelection",
            &[s.field(item, c"Name")],
            after::<true>,
        );
    }
    0
}
