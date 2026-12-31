//! Access the standalone services without loading the editor plugin.
use super::*;

// The standard library handles frontier, balanced and capture patterns.
// Both the pattern and the names are data passed to string.find.
pub(super) fn find(l: L, request: u64, term: &str, mut names: Vec<String>) {
    let mut matched = Vec::new();
    let result = run(l, |t| {
        let s = S(t);
        for (i, name) in names.iter().enumerate() {
            let at = s.call_global(c"string", c"find", 1, |s| {
                s.str(name);
                s.str(term);
                2
            });
            if s.kind(at) != T_NIL {
                matched.push(i);
            }
            s.pop(2);
        }
    });
    if result.is_ok() {
        for (to, &from) in matched.iter().enumerate() {
            names.swap(to, from);
        }
        names.truncate(matched.len());
    } else {
        // Keep incomplete patterns searchable literally while the user types.
        names.retain(|name| name.contains(term));
    }
    send(request, renium_ipc::Message::StartPageMatches(names));
}

pub(super) fn query(l: L, request: u64) {
    // Only the first query and a document close cross a session boundary.
    // Rereading Recents must not schedule an idle heap purge.
    let entering = request == 0 || !crate::frame::session_started();
    if entering {
        crate::frame::session_ready();
    }
    // SharedFlags/getFStringStudioDefaultNewTemplatePlaceId falls back on a failed lookup.
    let mut default_template = 95206881;
    let _ = run(l, |t| {
        let s = S(t);
        let game = s.global(c"game");
        let template = s.method(game, c"GetFastString", 1, |s| {
            s.str("StudioDefaultNewTemplatePlaceId");
            1
        });
        if let Some(id) = s.text(template).and_then(|v| v.parse().ok()) {
            default_template = id;
        }
    });
    // HomePage: SafeFlags.createGetFFlag('DebugShowStudioTour3'), false when undefined.
    let mut tutorial = false;
    let _ = run(l, |t| {
        let s = S(t);
        let game = s.global(c"game");
        let flag = s.method(game, c"GetFastFlag", 1, |s| {
            s.str("DebugShowStudioTour3");
            1
        });
        tutorial = unsafe { (api().toboolean)(t, flag) } != 0;
    });
    // PageController: TutorialPopup while getDaysSinceFirstUserLogin() <= 1 and not
    // isTutorialPopupClosed(). Never on top of a sign-in: the next start offers it.
    let mut popup = false;
    let _ = run(l, |t| {
        let s = S(t);
        let manager = s.service(c"StartPageService");
        let days = s.number(s.method(manager, c"getDaysSinceFirstUserLogin", 1, |_| 0));
        let closed = s.method(manager, c"isTutorialPopupClosed", 1, |_| 0);
        popup =
            days <= 1. && !crate::signin::asked() && unsafe { (api().toboolean)(t, closed) } == 0;
    });
    // GamePage's effects use StartPageService, including Studio's rollout checks.
    let mut os_warning = None;
    for (name, os) in [
        (
            c"shouldShowWinOSDeprecationWarning",
            renium_ipc::DeprecatedOs::Windows,
        ),
        (
            c"shouldShowMacOSDeprecationWarning",
            renium_ipc::DeprecatedOs::Mac,
        ),
    ] {
        let _ = run(l, |t| {
            let s = S(t);
            let manager = s.service(c"StartPageService");
            let show = s.method(manager, name, 1, |_| 0);
            if unsafe { (api().toboolean)(t, show) } != 0 {
                os_warning = Some(os);
            }
        });
        if os_warning.is_some() {
            break;
        }
    }
    // Pages: getEngineFeatureStudioAssistantPermissionsDefaultGrant.
    let mut agents = false;
    let _ = run(l, |t| {
        let s = S(t);
        let game = s.global(c"game");
        let feature = s.method(game, c"GetEngineFeature", 1, |s| {
            s.str("StudioAssistantPermissionsDefaultGrant");
            1
        });
        agents = unsafe { (api().toboolean)(t, feature) } != 0;
    });
    if let Err(e) = run(l, |t| {
        let s = S(t);
        let manager = s.service(c"StartPageService");
        let http = s.service(c"HttpService");
        let registry = |name| {
            let entries = s.method(manager, name, 1, |_| 0);
            let result = s.method(http, c"JSONEncode", 1, |s| {
                s.dup(entries);
                1
            });
            s.text(result).unwrap_or_default()
        };
        let studio = s.service(c"StudioService");
        let closed = s.method(manager, c"isTutorialBannerClosed", 1, |_| 0);
        let closed = unsafe { (api().toboolean)(t, closed) } != 0;
        let user_id = s.number(s.method(studio, c"GetUserId", 1, |_| 0)) as u64;
        send(
            request,
            renium_ipc::Message::StartPage {
                user_id,
                default_template,
                local: &registry(c"getLocalGamesFromRegistry"),
                recent: &registry(c"getRecentAPIGamesFromRegistry"),
                tutorial: tutorial || !closed,
                tour_card: closed,
                agents,
                popup,
                os_warning,
            },
        );
    }) {
        fail(request, &e);
    }
}

// StartPage tiles (TemplatesPage, PageMenu/NewButton, Home/Recents/Experiences)
// use openPlace with all three switches false and SessionChannel.get() (empty on
// the default channel).
pub(super) fn open(l: L, request: u64, universe: u64, place: u64) {
    OPEN_REQUEST.store(request, Relaxed);
    *PATH.lock().unwrap() = None;
    if let Err(e) = run(l, |t| {
        let s = S(t);
        let manager = s.service(c"StartPageService");
        s.method(manager, c"openPlace", 0, |s| {
            s.int(place as i64);
            s.int(universe as i64);
            for _ in 0..3 {
                unsafe { (api().pushboolean)(t, 0) };
            }
            s.str("");
            6
        });
    }) {
        OPEN_REQUEST.store(0, Relaxed);
        fail(request, &e);
    }
}

/// Tour3TutorialTile's Start and TutorialPopup's Start Tour: startTutorial opens the tour
/// place, whose document answers `request`. Their close buttons give `method` `true`.
pub(super) fn tutorial(l: L, request: u64, method: &CStr) {
    let start = method == c"startTutorial";
    if start {
        OPEN_REQUEST.store(request, Relaxed);
    }
    if let Err(e) = run(l, |t| {
        let s = S(t);
        let manager = s.service(c"StartPageService");
        s.method(manager, method, 0, |_| {
            if start {
                return 0;
            }
            unsafe { (api().pushboolean)(t, 1) };
            1
        });
    }) {
        OPEN_REQUEST.store(0, Relaxed);
        fail(request, &e);
    }
}
