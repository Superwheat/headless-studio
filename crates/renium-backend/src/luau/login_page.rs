//! The standalone VM before anybody is signed in. Studio then runs only the plugins that need
//! no user, of which the bundle keeps LoginPage. Its VM asks whether a login page is needed and
//! serves Quick Sign-In and the Start Page behind the login. Everything else starts with the
//! first plugin of the signed-in user, whose `plugin` has the components it needs.
use super::*;

const PLUGIN: &str = "sabuiltin_LoginPage.rbxm";
const PUMP: &CStr = c"renium.loginPump";
const SERVICES: &str = concat!(
    include_str!("../login.luau"),
    "\n",
    include_str!("../quick_sign_in.luau"),
    "\nreturn handlers"
);

/// The VM in this state.
pub(super) static VM: AtomicUsize = AtomicUsize::new(0);

/// Whether LoginPage's own scripts run on `l`.
pub(super) fn ours(l: L) -> bool {
    let mut ours = false;
    let _ = run(l, |t| {
        let s = S(t);
        ours = s.text(s.field(s.global(c"plugin"), c"Name")).as_deref() == Some(PLUGIN);
    });
    ours
}

pub(super) fn stage(l: L, global: usize) {
    VM.store(global, Relaxed);
    line(format_args!("luau: vm {global:#x} login stage"));
    if let Err(e) = run(l, |t| {
        let s = S(t);
        load_services(s, SERVICES, c"renium.lua", true, false);
        let heartbeat = s.field(s.service(c"RunService"), c"Heartbeat");
        connect_signal(s, heartbeat, pump);
        s.set(REGISTRY, PUMP);
    }) {
        crate::trace::fault(crate::worker::code::REQUEST, &format!("login stage: {e}"));
    }
}

unsafe extern "C-unwind" fn disabled(l: L) -> c_int {
    unsafe { (api().pushboolean)(l, 0) };
    1
}

/// Turn off LoginPage's own page in the result of `require(Bin.Common.defineLuaFlags)`: it
/// would create sign-in codes beside the shell's.
pub(super) fn disable(l: L) {
    let (s, a) = (S(l), api());
    let flags = s.top();
    unsafe { (a.pushcclosurek)(l, disabled, c"renium".as_ptr(), 0, std::ptr::null()) };
    s.set(flags, c"getFFlagEnableLoginPage");
}

/// Another plugin's first `require`: a user is signed in. Ends this state.
pub(super) fn take_over(l: L) -> bool {
    if ours(l) {
        return false;
    }
    VM.store(0, Relaxed);
    let _ = run(l, |t| emulation::disconnect(S(t), &[PUMP]));
    true
}

unsafe extern "C-unwind" fn requested(_: L) -> c_int {
    crate::signin::wanted(false);
    0
}

pub(super) const REQUESTED: CFn = requested;

unsafe extern "C-unwind" fn pump(l: L) -> c_int {
    while crate::signin::signed_out() {
        let job = {
            let mut jobs = QUEUES[Kind::Standalone as usize].jobs.lock().unwrap();
            let next = jobs.iter().position(|(_, job)| {
                matches!(
                    job,
                    Job::StartPage
                        | Job::Lua {
                            name: "quickSignIn",
                            ..
                        }
                )
            });
            next.and_then(|i| jobs.remove(i))
        };
        let Some((request, job)) = job else { break };
        execute(l, request, job);
    }
    0
}
