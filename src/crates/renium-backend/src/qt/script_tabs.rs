//! Whenever a script opens or closes, Studio's docking library takes every tab out of the bar and
//! puts them all back, with the bar's signals blocked. Qt laid out the whole bar at each of these
//! steps, so closing 200 scripts took minutes. A bar that isn't visible is only marked for a
//! layout, and here it gets one, at the end. The close buttons, which nobody can press here, would
//! each still lay it out.
use super::*;
use std::sync::atomic::AtomicUsize;

static CLOSABLE: AtomicUsize = AtomicUsize::new(0);
static BLOCK_SIGNALS: AtomicUsize = AtomicUsize::new(0);
/// The class of the bar with the scripts.
static SCRIPTS: AtomicUsize = AtomicUsize::new(0);
/// The bar whose tabs are being put back.
static REBUILT: AtomicUsize = AtomicUsize::new(0);

/// # Safety
/// `module` is Studio's docking library with bound imports.
pub(super) unsafe fn consider(module: *const u8, path: &str) {
    for (dll, symbol, hook, genuine) in [
        (
            "Qt5Widgets.dll",
            "?setTabsClosable@QTabBar@@QEAAX_N@Z",
            closable as *const () as usize,
            &CLOSABLE,
        ),
        (
            "Qt5Core.dll",
            "?blockSignals@QObject@@QEAA_N_N@Z",
            block_signals as *const () as usize,
            &BLOCK_SIGNALS,
        ),
    ] {
        // SAFETY: caller contract; each hook matches its export's signature.
        match unsafe { crate::iat::redirect(module, dll, symbol, hook) } {
            Ok(crate::iat::Redirect::Done(g)) => genuine.store(g, Relaxed),
            Ok(crate::iat::Redirect::Absent) => crate::trace::fault(
                crate::fault::IMPORT,
                &format!("{path} does not import {dll}!{symbol}"),
            ),
            Err(e) => crate::trace::fault(crate::fault::IMPORT, &format!("{path}: {e}")),
        }
    }
}

unsafe extern "C-unwind" fn closable(bar: usize, on: bool) {
    let _ours = crate::trace::Ours;
    // Only the bar with the scripts asks for the buttons.
    if on {
        SCRIPTS.store(meta(bar), Relaxed);
    }
    // SAFETY: the export this hook stands for, on its bar.
    unsafe {
        let genuine: unsafe extern "C-unwind" fn(usize, bool) =
            std::mem::transmute(CLOSABLE.load(Relaxed));
        genuine(bar, false)
    }
}

#[derive(Clone, Copy)]
struct Bar {
    visible: unsafe extern "C-unwind" fn(usize) -> bool,
    set: unsafe extern "C-unwind" fn(usize, c_int, bool),
    elide: unsafe extern "C-unwind" fn(usize) -> c_int,
    set_elide: unsafe extern "C-unwind" fn(usize, c_int),
}

fn bar() -> Option<Bar> {
    static BAR: OnceLock<Option<Bar>> = OnceLock::new();
    const W: &str = "Qt5Widgets.dll";
    let resolve = || -> Result<Bar, String> {
        Ok(Bar {
            visible: bind_dyn(W, "?isVisible@QWidget@@QEBA_NXZ")?,
            set: bind_dyn(W, "?setAttribute@QWidget@@QEAAXW4WidgetAttribute@Qt@@_N@Z")?,
            elide: bind_dyn(W, "?elideMode@QTabBar@@QEBA?AW4TextElideMode@Qt@@XZ")?,
            set_elide: bind_dyn(W, "?setElideMode@QTabBar@@QEAAXW4TextElideMode@Qt@@@Z")?,
        })
    };
    *BAR.get_or_init(|| resolve().ok())
}

unsafe extern "C-unwind" fn block_signals(object: usize, block: bool) -> bool {
    const VISIBLE: c_int = 15; // Qt::WA_WState_Visible
    let _ours = crate::trace::Ours;
    // SAFETY: the export this hook stands for, and QTabBar's own calls on a live bar, all on the
    // thread of Qt.
    unsafe {
        let genuine: unsafe extern "C-unwind" fn(usize, bool) -> bool =
            std::mem::transmute(BLOCK_SIGNALS.load(Relaxed));
        let rebuilt = REBUILT.load(Relaxed);
        if block
            && rebuilt == 0
            && meta(object) == SCRIPTS.load(Relaxed)
            && let Some(bar) = bar()
            && (bar.visible)(object)
        {
            let blocked = genuine(object, true);
            if !blocked {
                REBUILT.store(object, Relaxed);
                (bar.set)(object, VISIBLE, false);
            }
            return blocked;
        }
        if !block
            && object == rebuilt
            && let Some(bar) = bar()
        {
            REBUILT.store(0, Relaxed);
            (bar.set)(object, VISIBLE, true);
            (bar.set_elide)(object, (bar.elide)(object)); // one layout
        }
        genuine(object, block)
    }
}
