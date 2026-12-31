//! NotificationTray's optional standalone RibbonNotificationService.
use super::*;
use renium_ipc::{InboxCommand, InboxEvent, Message};

const SIGNALS: [&CStr; 3] = [
    c"NewNotificationFromRibbon",
    c"NotificationReadFromRibbon",
    c"AllNotificationsReadFromRibbon",
];
const USER: &CStr = c"renium.notificationUser";
const READ_EVENTS: &str = "NotificationPluginSignalRReadEvents";

unsafe extern "C-unwind" fn changed(l: L) -> c_int {
    let s = S(l);
    let user = s.number(GLOBALS - 1) as u64;
    let event = match s.number(GLOBALS - 2) as usize {
        0 => InboxEvent::New,
        1 => {
            let Some(id) = s.text(1) else { return 0 };
            InboxEvent::Read(id)
        }
        _ => InboxEvent::ReadAll,
    };
    send(0, Message::InboxEvent(user, event));
    0
}

pub(super) fn execute(l: L, command: InboxCommand) {
    let reads = matches!(command, InboxCommand::Watch(user) if user != 0)
        && emulation::plugin_flag(l, READ_EVENTS);
    // The plugin pcalls the service lookup. HTTP remains available on older hosts.
    let _ = run(l, |t| {
        let s = S(t);
        match &command {
            InboxCommand::Watch(user) => {
                emulation::disconnect(s, &SIGNALS);
                s.int(*user as i64);
                s.set(REGISTRY, USER);
                if *user == 0 {
                    return;
                }
                let service = s.service(c"RibbonNotificationService");
                for (i, signal) in SIGNALS.iter().take(if reads { 3 } else { 1 }).enumerate() {
                    s.method(s.field(service, signal), c"Connect", 1, |s| {
                        s.int(*user as i64);
                        s.int(i as i64);
                        unsafe {
                            (api().pushcclosurek)(
                                t,
                                changed,
                                c"inbox".as_ptr(),
                                2,
                                std::ptr::null(),
                            )
                        };
                        1
                    });
                    s.set(REGISTRY, signal);
                }
            }
            InboxCommand::Update { user, newest, seen } => {
                if s.number(s.field(REGISTRY, USER)) as u64 != *user {
                    return;
                }
                s.method(
                    s.service(c"RibbonNotificationService"),
                    c"OnNotificationUpdateFromPlugin",
                    0,
                    |s| {
                        s.str(newest);
                        s.str(seen);
                        2
                    },
                );
            }
        }
    });
}
