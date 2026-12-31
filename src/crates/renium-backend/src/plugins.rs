//! M9: third-party plugins.
//!
//! Listing, lifecycle, commands and widgets run Studio's own services from the document's
//! built-in VM (`backend.luau`): `PluginService`, `PluginDebugService`, `StudioService`, the
//! `Actions` plugin component and `PluginManagementService`. Studio unloads a local plugin
//! only when it deletes it, so a disabled local plugin is kept in a store beside the Plugins
//! folder and loaded again from there. Commands trigger the plugin's own `QAction`, named
//! `<plugin id>_<item id>`. Pointer and wheel input are Qt events posted to the widget's
//! `QEngineWidget`; keys and text go through the engine's `VirtualInput` for the gui. Close
//! is the relay panel's close; widget frames are bridged surfaces (see `frame.rs`).
//! Every menu the host shows through `QMenu::popup` or `QMenu::exec` is announced instead.
//!
//! Input units: widget-local device pixels; `button` 0 left, 1 right, 2 middle; `buttons`
//! and `mods` are bit sets (buttons: left 1, right 2, middle 4; mods: shift 1, ctrl 2,
//! alt 4, meta 8); wheel `dx`/`dy` are notches, positive away from the user.
use crate::frame::{self, Target};
use crate::luau::{self, Job};
use crate::qt;
use crate::trace::line;
use crate::worker::code;
use core::ffi::{c_char, c_void};
use renium_ipc::{
    Batch, Frame, InputTarget, Message, PluginCommand, PluginInfo, PluginInputEvent,
    PluginMenuItem, PluginSource, PluginTool, PluginWidget, WidgetKind,
};
use serde::Deserialize;
use serde_json::json;
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering::*};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long commands, panel opens and menu choices keep the engine stepping. It must span
/// the 0.25 s plugin snapshot poll in `backend.luau`, or the resulting state is never sent.
pub(crate) const SETTLE_MS: u64 = 500;

fn roblox(dir: &str) -> PathBuf {
    if let Some(root) = crate::fs::isolate_dir() {
        return root.map(|r| r.join(dir)).unwrap_or_default();
    }
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default())
        .join("Roblox")
        .join(dir)
}

/// File names in a folder under the Roblox data folder: `Plugins` holds the loaded local
/// plugins, `ReniumDisabledPlugins` the ones disabled through the bridge.
fn files(folder: &str) -> Vec<String> {
    let dir;
    let folders = if folder == "Plugins" && crate::fs::isolate_dir().is_some() {
        crate::fs::plugin_dirs()
    } else {
        dir = roblox(folder);
        [Some(dir.as_path()), None]
    };
    let files = folders.into_iter().flatten().flat_map(std::fs::read_dir);
    let mut files: Vec<_> = files
        .flatten()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect();
    files.sort();
    files.dedup();
    files
}

/// Studio searches subfolders too. An empty folder or a settings file must not keep it running.
fn contains_plugin(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            return contains_plugin(&path);
        }
        path.extension().is_some_and(|x| {
            ["lua", "rbxm", "rbxmx"]
                .iter()
                .any(|&p| x.eq_ignore_ascii_case(p))
        })
    })
}

/// Check Studio's configured PluginsDir only when the session or plugin list changes.
pub(crate) fn has_local_plugins() -> bool {
    if crate::fs::isolate_dir().is_some() {
        return crate::fs::plugin_dirs()
            .into_iter()
            .flatten()
            .any(contains_plugin);
    }
    contains_plugin(&renium_ipc::plugins_dir(&crate::d3d::local_app_data()))
}

fn lua(request: u64, op: &str, args: serde_json::Value) -> Result<(), String> {
    let (installed, disabled) = (files("Plugins"), files("ReniumDisabledPlugins"));
    let args =
        json!({ "op": op, "args": args, "local": installed, "disabled": disabled }).to_string();
    luau::submit(
        request,
        Job::Lua {
            name: "plugin",
            args,
            raw: luau::Raw(Vec::new()),
        },
    );
    Ok(())
}

/// The rest of `QueryPlugins` in a test's own process, whose game has listed the panels.
pub fn buttons(request: u64) -> Result<(), String> {
    lua(request, "buttons", json!({}))
}

fn fault(request: u64, detail: &str) -> Result<(), String> {
    luau::reply(
        request,
        Message::BackendFault {
            code: code::REQUEST,
            detail,
        },
    );
    Ok(())
}

/// Move a local plugin between the Plugins folder and the disabled store, keeping a copy
/// on the side it leaves until Studio has unloaded it.
fn store(file: &str, enable: bool) -> std::io::Result<()> {
    let (live, kept) = (
        roblox("Plugins").join(file),
        roblox("ReniumDisabledPlugins"),
    );
    std::fs::create_dir_all(&kept)?;
    if enable {
        std::fs::copy(kept.join(file), live)?;
        std::fs::remove_file(kept.join(file))
    } else {
        std::fs::copy(live, kept.join(file)).map(drop)
    }
}

// None bypasses both wait_input and skip_presents. Re-arming either for every
// viewport move can keep a requested frame from ever reaching the shell.
fn input_delay(target: InputTarget<'_>, event: PluginInputEvent<'_>, play: bool) -> Option<u8> {
    use PluginInputEvent::*;
    match (target, event) {
        (InputTarget::Viewport, Pointer { .. }) => None,
        _ if play => None,
        (_, Wheel { .. } | Focus(_)) => Some(0),
        _ => Some(1),
    }
}

#[derive(Debug, PartialEq)]
struct PendingPointer {
    target: Target,
    hwnd: usize,
    event: PluginInputEvent<'static>,
    play: bool,
    sealed: bool,
}

static PENDING_POINTERS: Mutex<VecDeque<PendingPointer>> = Mutex::new(VecDeque::new());

fn queue_pointer(queue: &mut VecDeque<PendingPointer>, next: PendingPointer) -> bool {
    if let Some(prev) = queue.back_mut()
        && !prev.sealed
        && prev.target == next.target
        && prev.hwnd == next.hwnd
        && prev.play == next.play
    {
        *prev = next;
        return false;
    }
    queue.push_back(next);
    true
}

fn deliver_pointer(p: PendingPointer) {
    if !p.play {
        frame::ensure_visible(&p.target);
    }
    let w = qt::find(p.hwnd);
    if w != 0 {
        let _ = input(w, p.event, "");
    }
}

fn flush_pending_pointer() {
    let Some(p) = PENDING_POINTERS.lock().unwrap().pop_front() else {
        return;
    };
    deliver_pointer(p);
}

#[test]
fn viewport_motion_never_holds_a_present() {
    let motion = PluginInputEvent::Pointer {
        x: 1.,
        y: 1.,
        buttons: 1,
        mods: 0,
    };
    assert_eq!(input_delay(InputTarget::Viewport, motion, false), None);
    assert_eq!(
        input_delay(InputTarget::Widget("dock"), motion, false),
        Some(1)
    );
}

#[test]
fn pending_pointer_coalesces_same_target_and_flushes_on_target_switch() {
    let mk = |target: Target, x: f32| PendingPointer {
        target,
        hwnd: 1,
        event: PluginInputEvent::Pointer {
            x,
            y: 2.,
            buttons: 0,
            mods: 0,
        },
        play: true,
        sealed: false,
    };
    let mut queue = VecDeque::new();
    assert!(queue_pointer(&mut queue, mk(Target::Viewport, 10.)));
    assert!(!queue_pointer(&mut queue, mk(Target::Viewport, 20.)));
    queue.back_mut().unwrap().sealed = true;
    assert!(queue_pointer(&mut queue, mk(Target::Viewport, 25.)));
    assert!(queue_pointer(
        &mut queue,
        mk(Target::Widget("w".into()), 30.)
    ));
    assert_eq!(
        queue.pop_front(),
        Some(PendingPointer {
            sealed: true,
            ..mk(Target::Viewport, 20.)
        })
    );
    assert_eq!(queue.pop_front(), Some(mk(Target::Viewport, 25.)));
}

/// The M9 commands. `None` for every other message.
pub fn dispatch(frame: &Frame<'_>) -> Option<Result<(), String>> {
    park::on_ipc(&frame.message);
    if matches!(frame.message, Message::StopPlay | Message::StartPlay(_))
        && crate::headless::no_shell()
        && HELD.fetch_and(!1, Relaxed) & 1 != 0
    {
        let _ = qt::on_main(|| end_drag(None));
    }
    let r = frame.request;
    if matches!(
        frame.message,
        Message::PluginInput { .. } | Message::StopPlay | Message::StartPlay(_)
    ) && !matches!(
        frame.message,
        Message::PluginInput {
            target: InputTarget::Viewport,
            event: PluginInputEvent::Pointer { .. }
        }
    ) && let Some(prev) = PENDING_POINTERS.lock().unwrap().back_mut()
    {
        prev.sealed = true;
    }
    let asset = |id: &str| {
        id.strip_prefix("cloud_")
            .and_then(|a| a.parse::<u64>().ok())
    };
    Some(match &frame.message {
        Message::QueryPlugins => lua(r, "list", json!({})),
        Message::DeactivatePlugin(id) => {
            luau::submit(r, Job::DeactivatePlugin(id.to_string()));
            Ok(())
        }
        Message::SetPluginEnabled { id, enabled } => match (id.strip_prefix("user_"), asset(id)) {
            (Some(file), _) => match store(file, *enabled) {
                Ok(()) => lua(
                    r,
                    if *enabled { "load" } else { "delete" },
                    json!({ "id": id }),
                ),
                Err(e) => fault(r, &format!("{file}: {e}")),
            },
            (_, Some(a)) => lua(r, "cloud", json!({ "asset": a, "enabled": enabled })),
            _ => fault(r, "built-in plugins have no enable switch"),
        },
        Message::ReloadPlugin { id } => lua(r, "reload", json!({ "id": id, "asset": asset(id) })),
        Message::InstallPlugin {
            path: Some(path), ..
        } => {
            let src = Path::new(path);
            let name = src.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            let dir = roblox("Plugins");
            match std::fs::create_dir_all(&dir).and_then(|()| std::fs::copy(src, dir.join(name))) {
                Ok(_) => lua(r, "load", json!({ "id": format!("user_{name}") })),
                Err(e) => fault(r, &format!("{path}: {e}")),
            }
        }
        Message::InstallPlugin { asset_id, .. } => lua(r, "install", json!({ "asset": asset_id })),
        Message::UninstallPlugin { id } => {
            let file = id.strip_prefix("user_").unwrap_or_default();
            if !file.is_empty() && files("ReniumDisabledPlugins").iter().any(|d| d == file) {
                match std::fs::remove_file(roblox("ReniumDisabledPlugins").join(file)) {
                    Ok(()) => lua(r, "list", json!({})),
                    Err(e) => fault(r, &format!("{file}: {e}")),
                }
            } else {
                lua(r, "uninstall", json!({ "id": id, "asset": asset(id) }))
            }
        }
        Message::ActivatePluginCommand { uri } => {
            // ShortcutHelpAction synchronously opens a Qt dialog. Only its asynchronous
            // keep-changes prompt needs engine steps (input_config::input).
            let dialog = *uri == "shortcutHelpAction";
            let uri = uri.to_string();
            let queued = qt::on_main(move || {
                match qt::trigger(&uri) {
                    // The key of a disabled action does nothing in Studio.
                    Err(e) if crate::headless::no_shell() || !e.ends_with("disabled right now") => {
                        luau::fail(r, &e)
                    }
                    // Studio does it in the next step of the place.
                    _ if renium_ipc::TURN_ACTIONS.contains(&uri.as_str()) => {
                        let _ = lua(r, "settled", json!({}));
                    }
                    Ok(()) if renium_ipc::OVERLAY_ACTIONS.contains(&uri.as_str()) => {
                        luau::reply(r, Message::ActivatePluginCommand { uri: &uri });
                    }
                    _ => {}
                }
            });
            if dialog { queued } else { settle(queued) }
        }
        Message::RibbonTool { action, local } => {
            let (action, local) = (action.to_string(), *local);
            settle(qt::on_main(move || {
                if let Err(e) = show_tool(&action, local) {
                    line(format_args!("plugins: the ribbon's tool: {e}"));
                }
            }))
        }
        Message::SetPluginWidgetOpen { id, open: true } => {
            frame::hold(SETTLE_MS);
            lua(r, "open", json!({ "id": id }))
        }
        Message::SetPluginWidgetOpen { id, open: false } => {
            on_widget(r, Target::Widget(id.to_string()), |w| {
                // The relay runs a plugin's BindToClose handler for the panel's close event
                // and ignores the event; otherwise the panel closes as its close button does.
                let g = gui();
                let panel = qt::parent(w);
                let tracked = qt::track(panel)?;
                let mut event = [0u64; 8];
                let e = event.as_mut_ptr() as *mut c_void;
                // SAFETY: a QCloseEvent (a plain QEvent) on the stack, delivered synchronously.
                unsafe {
                    (g.close_new)(e);
                    (g.send_event)(panel as _, e);
                    // QEvent: vptr, d, type, then the posted, spontaneous and accepted bits.
                    if *(e as *const u8).add(18) & 4 != 0 && tracked.is(panel) {
                        (g.close_panel)(panel as _);
                    }
                    drop_event(e);
                }
                Ok(())
            })
        }
        Message::RequestPluginFrame {
            id,
            width,
            height,
            scale,
        } => {
            frame::request(Target::Widget(id.to_string()), r, *width, *height, *scale);
            Ok(())
        }
        Message::PluginInput { target, event } => {
            let play = matches!(target, InputTarget::Viewport) && luau::play_active();
            if matches!(target, InputTarget::Viewport) {
                match *event {
                    PluginInputEvent::Button { button, down, .. } if play || !down => {
                        crate::window::on_play_button(button, down)
                    }
                    PluginInputEvent::Focus(false) => crate::window::on_play_button(1, false),
                    _ => {}
                }
            }
            if play
                && matches!(event, PluginInputEvent::Pointer { .. })
                && crate::window::mouse_locked_active()
            {
                return Some(Ok(()));
            }
            let delay = input_delay(*target, *event, play);
            let target = match target {
                InputTarget::Viewport => frame::active_viewport(),
                InputTarget::Widget(id) => Target::Widget(id.to_string()),
            };
            // A panel may have gone since, as with the end of a test.
            let Some(hwnd) = frame::window(&target) else {
                return Some(Ok(()));
            };
            let mut event = *event;
            if let PluginInputEvent::Pointer { x, y, .. }
            | PluginInputEvent::Button { x, y, .. }
            | PluginInputEvent::Wheel { x, y, .. } = &mut event
                && !matches!(target, Target::Widget(_))
            {
                // The view's points are in units, its widget is in pixels.
                let scale = frame::scale(hwnd);
                [*x, *y] = [*x, *y].map(|v| (v * scale).round());
            }
            if let PluginInputEvent::Pointer {
                x,
                y,
                buttons,
                mods,
            } = event
                && delay.is_none()
            {
                let schedule = queue_pointer(
                    &mut PENDING_POINTERS.lock().unwrap(),
                    PendingPointer {
                        target,
                        hwnd,
                        play,
                        sealed: false,
                        event: PluginInputEvent::Pointer {
                            x,
                            y,
                            buttons,
                            mods,
                        },
                    },
                );
                if schedule {
                    return Some(qt::on_main(flush_pending_pointer));
                }
                return Some(Ok(()));
            }
            let pending = delay.map(|skip| (frame::note_input(&target), skip));
            let text = match &mut event {
                PluginInputEvent::Text(t)
                | PluginInputEvent::Compose(t)
                | PluginInputEvent::Key { text: t, .. } => std::mem::take(t).to_string(),
                _ => String::new(),
            };
            // SAFETY: `event` borrows nothing once its text is owned.
            let event: PluginInputEvent<'static> = unsafe { std::mem::transmute(event) };
            qt::on_main(move || {
                send_input(Input {
                    request: r,
                    target,
                    hwnd,
                    event,
                    text,
                    play,
                    pending,
                })
            })
        }
        Message::PluginDrag(false) => qt::on_main(|| end_drag(None)),
        Message::ChoosePluginMenuItem { menu, index } => {
            let (menu, index) = (*menu as usize, *index);
            settle(qt::on_main(move || {
                if let Err(e) = choose(menu, index) {
                    luau::fail(r, &e);
                }
            }))
        }
        _ => return None,
    })
}

/// Studio's actions of the ribbon's tools, of which `Plugin:GetSelectedRibbonTool` tells the checked
/// one.
const TOOLS: [&str; 6] = [
    "advArrowToolAction",
    "advTranslateAction",
    "resizeAction",
    "advRotateAction",
    "Transform",
    "editPivotAction",
];
static TOOL_ACTIONS: OnceLock<Vec<usize>> = OnceLock::new();

const WIDGETS: &str = "Qt5Widgets.dll";

fn find(name: &str) -> Result<usize, String> {
    qt::action(name).ok_or(format!("the engine has no action named {name}"))
}

/// Check the action of the ribbon's tool.
fn check_tool(tool: &str) -> Result<(), String> {
    if TOOL_ACTIONS.get().is_none() {
        let actions = TOOLS.into_iter().map(find).collect::<Result<Vec<_>, _>>()?;
        let block: unsafe extern "C" fn(usize, bool) -> bool =
            qt::bind_dyn("Qt5Core.dll", "?blockSignals@QObject@@QEAA_N_N@Z")?;
        let checkable: unsafe extern "C" fn(usize, bool) =
            qt::bind_dyn(WIDGETS, "?setCheckable@QAction@@QEAAX_N@Z")?;
        for &action in &actions {
            // SAFETY: as below. Whoever heard of a change would start Studio's own tool beside ours.
            // Studio's pivot tool, which makes its action checkable, does not run here.
            unsafe {
                block(action, true);
                checkable(action, true);
            }
        }
        let _ = TOOL_ACTIONS.set(actions);
    }
    let check: unsafe extern "C-unwind" fn(usize, bool) =
        qt::bind_dyn(WIDGETS, "?setChecked@QAction@@QEAAX_N@Z")?;
    for (&action, name) in TOOL_ACTIONS.get().unwrap().iter().zip(TOOLS) {
        // SAFETY: an action of the main window, which lives as long as the engine, on its thread.
        unsafe { check(action, name == tool) };
    }
    Ok(())
}

/// Check the action of the ribbon's tool, and the one that is `StudioService.UseLocalSpace`.
fn show_tool(tool: &str, local: bool) -> Result<(), String> {
    check_tool(tool)?;
    let checked: unsafe extern "C" fn(usize) -> bool =
        qt::bind_dyn(WIDGETS, "?isChecked@QAction@@QEBA_NXZ")?;
    let space = find("toggleLocalSpaceAction")?;
    // SAFETY: as above.
    if unsafe { checked(space) } != local {
        qt::activate(space)?;
    }
    Ok(())
}

/// The shell handles tools it registered with `show_tool`. In headless Studio's own plugins
/// take the action, including releasing and restoring a tool around another plugin's turn.
pub(crate) fn pick_tool(action: usize) -> bool {
    let tools = TOOL_ACTIONS.get();
    let Some(i) = tools.and_then(|t| t.iter().position(|&a| a == action)) else {
        return false;
    };
    luau::reply(0, Message::ActivatePluginCommand { uri: TOOLS[i] });
    true
}

fn settle(queued: Result<(), String>) -> Result<(), String> {
    frame::hold(SETTLE_MS);
    queued
}

/// Run `f` on the main thread with the native widget of `target`'s engine widget.
fn on_widget(
    request: u64,
    target: Target,
    f: impl FnOnce(usize) -> Result<(), String> + Send + 'static,
) -> Result<(), String> {
    let Some(hwnd) = frame::window(&target) else {
        return fault(request, &format!("{target:?} is not open"));
    };
    settle(qt::on_main(move || {
        let w = qt::find(hwnd);
        if let Err(e) = if w == 0 {
            Err("the widget is gone".into())
        } else {
            f(w)
        } {
            luau::fail(request, &e);
        }
    }))
}

// ---------------------------------------------------------------------------------------
// Replies of the Luau side.

#[derive(Deserialize)]
pub enum Out {
    /// A request answered by its effects alone.
    Quiet,
    Plugins(Vec<Info>),
    Commands {
        removed: Vec<String>,
        upserted: Vec<Command>,
        tools: Option<Vec<PluginTool>>,
    },
    Widgets {
        removed: Vec<String>,
        upserted: Vec<Widget>,
    },
}

#[derive(Deserialize)]
pub struct Info {
    id: String,
    name: String,
    source: PluginSource,
    asset_id: u64,
    version: u64,
    enabled: bool,
    loaded: bool,
}

#[derive(Deserialize)]
pub struct Command {
    uri: String,
    plugin_id: String,
    model: String,
    ribbon: bool,
    text: String,
    tooltip: String,
    icon: String,
    shortcut: String,
    enabled: bool,
    checkable: bool,
    checked: bool,
}

#[derive(Deserialize)]
pub struct Widget {
    id: String,
    plugin_id: String,
    title: String,
    kind: WidgetKind,
    open: bool,
    min_size: [u32; 2],
}

fn ids(v: &[String]) -> Vec<&str> {
    v.iter().map(String::as_str).collect()
}

pub fn send(request: u64, out: &Out) {
    match out {
        Out::Quiet => {}
        Out::Plugins(list) => {
            let list: Vec<_> = list
                .iter()
                .map(|p| PluginInfo {
                    id: &p.id,
                    name: &p.name,
                    source: p.source,
                    asset_id: p.asset_id,
                    version: p.version,
                    enabled: p.enabled,
                    loaded: p.loaded,
                })
                .collect();
            frame::hold(SETTLE_MS);
            park::unpark_for(SETTLE_MS + 100);
            luau::reply(request, Message::Plugins(Batch::Borrowed(&list)));
        }
        Out::Commands {
            removed,
            upserted,
            tools,
        } => {
            let upserted: Vec<_> = upserted
                .iter()
                .map(|c| PluginCommand {
                    uri: &c.uri,
                    plugin_id: &c.plugin_id,
                    model: &c.model,
                    ribbon: c.ribbon,
                    text: &c.text,
                    tooltip: &c.tooltip,
                    icon: &c.icon,
                    shortcut: &c.shortcut,
                    enabled: c.enabled,
                    checkable: c.checkable,
                    checked: c.checked,
                })
                .collect();
            let removed = ids(removed);
            luau::reply(
                request,
                Message::PluginCommandsChanged {
                    removed: Batch::Borrowed(&removed),
                    upserted: Batch::Borrowed(&upserted),
                    tools: tools.as_deref().map(Batch::Borrowed),
                },
            );
        }
        Out::Widgets { removed, upserted } => {
            let upserted: Vec<_> = upserted
                .iter()
                .map(|w| {
                    let (kind, min_size) = if w.kind == WidgetKind::Dock {
                        frame::widget_dock(&w.id)
                    } else {
                        None
                    }
                    .unwrap_or((w.kind, w.min_size));
                    PluginWidget {
                        id: &w.id,
                        plugin_id: &w.plugin_id,
                        title: &w.title,
                        kind,
                        open: w.open,
                        min_size,
                    }
                })
                .collect();
            let removed = ids(removed);
            luau::reply(
                request,
                Message::PluginWidgetsChanged {
                    removed: Batch::Borrowed(&removed),
                    upserted: Batch::Borrowed(&upserted),
                },
            );
        }
    }
}

// ---------------------------------------------------------------------------------------
// Qt events.

type PointF = [f64; 2];

struct Gui {
    mouse_new: unsafe extern "C" fn(
        *mut c_void,
        i32,
        *const PointF,
        *const PointF,
        *const PointF,
        i32,
        i32,
        i32,
    ) -> *mut c_void,
    wheel_new: unsafe extern "C" fn(
        *mut c_void,
        *const PointF,
        *const PointF,
        u64,
        u64,
        i32,
        i32,
        i32,
        bool,
        i32,
    ) -> *mut c_void,
    key_new: unsafe extern "C" fn(
        *mut c_void,
        i32,
        i32,
        i32,
        u32,
        u32,
        u32,
        *const c_void,
        bool,
        u16,
    ) -> *mut c_void,
    key_upper: extern "C" fn(u32) -> u32,
    focus_new: unsafe extern "C" fn(*mut c_void, i32, i32) -> *mut c_void,
    event_new: unsafe extern "C" fn(*mut c_void, i32) -> *mut c_void,
    close_new: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    ime_new: unsafe extern "C" fn(*mut c_void, *const c_void, *const *mut c_void) -> *mut c_void,
    ime_commit: unsafe extern "C" fn(*mut c_void, *const c_void, i32, i32),
    to_rect: unsafe extern "C" fn(*const [u64; 2], *mut [f64; 4]) -> *mut c_void,
    variant_drop: unsafe extern "C" fn(*mut [u64; 2]),
    send_event: unsafe extern "C" fn(*mut c_void, *mut c_void) -> bool,
    close_panel: unsafe extern "C" fn(*mut c_void),
    set_focus: unsafe extern "C" fn(*mut c_void, i32),
    map_to_global: unsafe extern "C" fn(*mut c_void, *mut [i32; 2], *const [i32; 2]) -> *mut c_void,
    is_separator: unsafe extern "C" fn(*mut c_void) -> bool,
    is_checkable: unsafe extern "C" fn(*mut c_void) -> bool,
    is_checked: unsafe extern "C" fn(*mut c_void) -> bool,
    is_visible: unsafe extern "C" fn(*mut c_void) -> bool,
    submenu: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    menu_action: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    remove_action: unsafe extern "C-unwind" fn(*mut c_void, *mut c_void),
    drag_data: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    drag_source: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    drag_enter: unsafe extern "C" fn(
        *mut c_void,
        *const [i32; 2],
        i32,
        *mut c_void,
        i32,
        i32,
    ) -> *mut c_void,
    drag_move: unsafe extern "C" fn(
        *mut c_void,
        *const [i32; 2],
        i32,
        *mut c_void,
        i32,
        i32,
        i32,
    ) -> *mut c_void,
    drop_new: unsafe extern "C" fn(
        *mut c_void,
        *const PointF,
        i32,
        *mut c_void,
        i32,
        i32,
        i32,
    ) -> *mut c_void,
    drag_leave: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    loop_new: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void,
    loop_exec: unsafe extern "C" fn(*mut c_void, i32) -> i32,
    loop_exit: unsafe extern "C" fn(*mut c_void, i32),
    loop_drop: unsafe extern "C" fn(*mut c_void),
    connect: unsafe extern "C" fn(
        *mut usize,
        *mut c_void,
        *const c_char,
        *mut c_void,
        *const c_char,
        i32,
    ) -> *mut usize,
    connection_drop: unsafe extern "C" fn(*mut usize),
    free: unsafe extern "C" fn(*mut c_void),
    triggered: unsafe extern "C" fn(*mut c_void, *mut c_void),
    about_to_hide: unsafe extern "C" fn(*mut c_void),
}

fn resolve() -> Result<Gui, String> {
    use qt::bind_dyn as b;
    let (g, w, c) = ("Qt5Gui.dll", "Qt5Widgets.dll", "Qt5Core.dll");
    Ok(Gui {
        mouse_new: b(
            g,
            "??0QMouseEvent@@QEAA@W4Type@QEvent@@AEBVQPointF@@11W4MouseButton@Qt@@V?$QFlags@W4MouseButton@Qt@@@@V?$QFlags@W4KeyboardModifier@Qt@@@@@Z",
        )?,
        wheel_new: b(
            g,
            "??0QWheelEvent@@QEAA@VQPointF@@0VQPoint@@1V?$QFlags@W4MouseButton@Qt@@@@V?$QFlags@W4KeyboardModifier@Qt@@@@W4ScrollPhase@Qt@@_NW4MouseEventSource@6@@Z",
        )?,
        key_new: b(
            g,
            "??0QKeyEvent@@QEAA@W4Type@QEvent@@HV?$QFlags@W4KeyboardModifier@Qt@@@@IIIAEBVQString@@_NG@Z",
        )?,
        key_upper: qt::key_upper()?,
        focus_new: b(
            g,
            "??0QFocusEvent@@QEAA@W4Type@QEvent@@W4FocusReason@Qt@@@Z",
        )?,
        event_new: b(c, "??0QEvent@@QEAA@W4Type@0@@Z")?,
        close_new: b(g, "??0QCloseEvent@@QEAA@XZ")?,
        ime_new: b(
            g,
            "??0QInputMethodEvent@@QEAA@AEBVQString@@AEBV?$QList@VAttribute@QInputMethodEvent@@@@@Z",
        )?,
        ime_commit: b(
            g,
            "?setCommitString@QInputMethodEvent@@QEAAXAEBVQString@@HH@Z",
        )?,
        to_rect: b(c, "?toRectF@QVariant@@QEBA?AVQRectF@@XZ")?,
        variant_drop: b(c, "??1QVariant@@QEAA@XZ")?,
        send_event: b(
            c,
            "?sendEvent@QCoreApplication@@SA_NPEAVQObject@@PEAVQEvent@@@Z",
        )?,
        close_panel: b(
            "QtitanDocking.dll",
            "?closePanel@DockWidgetPanel@Qtitan@@UEAAXXZ",
        )?,
        set_focus: b(w, "?setFocus@QWidget@@QEAAXW4FocusReason@Qt@@@Z")?,
        map_to_global: b(w, "?mapToGlobal@QWidget@@QEBA?AVQPoint@@AEBV2@@Z")?,
        is_separator: b(w, "?isSeparator@QAction@@QEBA_NXZ")?,
        is_checkable: b(w, "?isCheckable@QAction@@QEBA_NXZ")?,
        is_checked: b(w, "?isChecked@QAction@@QEBA_NXZ")?,
        is_visible: b(w, "?isVisible@QAction@@QEBA_NXZ")?,
        submenu: b(w, "?menu@QAction@@QEBAPEAVQMenu@@XZ")?,
        menu_action: b(w, "?menuAction@QMenu@@QEBAPEAVQAction@@XZ")?,
        remove_action: b(w, "?removeAction@QWidget@@QEAAXPEAVQAction@@@Z")?,
        drag_data: b(g, "?mimeData@QDrag@@QEBAPEAVQMimeData@@XZ")?,
        drag_source: b(g, "?source@QDrag@@QEBAPEAVQObject@@XZ")?,
        drag_enter: b(
            g,
            "??0QDragEnterEvent@@QEAA@AEBVQPoint@@V?$QFlags@W4DropAction@Qt@@@@PEBVQMimeData@@V?$QFlags@W4MouseButton@Qt@@@@V?$QFlags@W4KeyboardModifier@Qt@@@@@Z",
        )?,
        drag_move: b(
            g,
            "??0QDragMoveEvent@@QEAA@AEBVQPoint@@V?$QFlags@W4DropAction@Qt@@@@PEBVQMimeData@@V?$QFlags@W4MouseButton@Qt@@@@V?$QFlags@W4KeyboardModifier@Qt@@@@W4Type@QEvent@@@Z",
        )?,
        drop_new: b(
            g,
            "??0QDropEvent@@QEAA@AEBVQPointF@@V?$QFlags@W4DropAction@Qt@@@@PEBVQMimeData@@V?$QFlags@W4MouseButton@Qt@@@@V?$QFlags@W4KeyboardModifier@Qt@@@@W4Type@QEvent@@@Z",
        )?,
        drag_leave: b(g, "??0QDragLeaveEvent@@QEAA@XZ")?,
        loop_new: b(c, "??0QEventLoop@@QEAA@PEAVQObject@@@Z")?,
        loop_exec: b(
            c,
            "?exec@QEventLoop@@QEAAHV?$QFlags@W4ProcessEventsFlag@QEventLoop@@@@@Z",
        )?,
        loop_exit: b(c, "?exit@QEventLoop@@QEAAXH@Z")?,
        loop_drop: b(c, "??1QEventLoop@@UEAA@XZ")?,
        connect: b(
            c,
            "?connect@QObject@@SA?AVConnection@QMetaObject@@PEBV1@PEBD01W4ConnectionType@Qt@@@Z",
        )?,
        connection_drop: b(c, "??1Connection@QMetaObject@@QEAA@XZ")?,
        free: b("ucrtbase.dll", "free")?,
        triggered: b(w, "?triggered@QMenu@@QEAAXPEAVQAction@@@Z")?,
        about_to_hide: b(w, "?aboutToHide@QMenu@@QEAAXXZ")?,
    })
}

fn gui() -> &'static Gui {
    static GUI: OnceLock<Gui> = OnceLock::new();
    GUI.get_or_init(|| resolve().unwrap_or_else(|e| crate::trace::fault(code::QT, &e)))
}

/// Tells the shell now and at every change whether Studio's `switches` are on in this process of
/// a test. Main thread only.
pub fn watch_switches(switches: &[&str]) {
    for action in switches.iter().filter_map(|name| qt::action(name)) {
        let meta = "?staticMetaObject@QAction@@2UQMetaObject@@B";
        let changed = "?changed@QAction@@QEAAXXZ";
        if let Err(e) = qt::connect(action, "Qt5Widgets.dll", changed, meta, tell_switch) {
            line(format_args!("plugins: a switch: {e}"));
        }
        tell_switch(action);
    }
}

fn tell_switch(action: usize) {
    let name = qt::object_name(action).unwrap_or_default();
    let known = renium_ipc::NATIVE_ACTIONS.iter().find(|a| a.1 == name);
    let state = renium_ipc::RibbonState {
        uri: known.map_or("", |a| a.0).into(),
        enabled: qt::action_state(action).is_ok_and(|s| s.1),
        checkable: true,
        // SAFETY: a const member of a live QAction.
        checked: unsafe { (gui().is_checked)(action as *mut c_void) },
        nonexistent: false,
        visible: true,
        ribbon: true,
        presentation: None,
    };
    luau::reply(
        0,
        Message::RibbonCatalog {
            actions: [].as_slice().into(),
            settings: [].as_slice().into(),
            states: [state].as_slice().into(),
        },
    );
}

/// `Qt::Key` of a Windows virtual key, for the keys the engine binds by key code.
fn qt_key(vk: u16) -> i32 {
    let special = |k: i32| 0x0100_0000 | k;
    match vk {
        0x30..=0x39 | 0x41..=0x5A | 0x20 => i32::from(vk),
        0x08 => special(0x03),
        0x09 => special(0x01),
        0x0C => special(0x0B),
        0x0D => special(0x04),
        0x13 => special(0x08),
        0x14 => special(0x24),
        0x1B => special(0x00),
        0x10 => special(0x20),
        0x11 => special(0x21),
        0x12 => special(0x23),
        0x21 => special(0x16),
        0x22 => special(0x17),
        0x23 => special(0x11),
        0x24 => special(0x10),
        0x25..=0x28 => special(0x12 + i32::from(vk - 0x25)),
        0x2D => special(0x06),
        0x2E => special(0x07),
        0x5B | 0x5C => special(0x22),
        0x5D => special(0x55),
        0x90 => special(0x25),
        0x91 => special(0x26),
        0x70..=0x87 => special(0x30 + i32::from(vk - 0x70)),
        0xA6 => special(0x61),
        0xA7 => special(0x62),
        _ => 0,
    }
}

unsafe fn drop_event(e: *mut c_void) {
    let dtor: unsafe extern "C" fn(*mut c_void, u32) =
        unsafe { std::mem::transmute(**(e as *const *const usize)) };
    unsafe { dtor(e, 0) };
}

/// The drag `drag_exec` waits for: its data and actions, its event loop, the widget it is over and
/// what a drop there does.
struct Dragged {
    source: usize,
    data: usize,
    actions: i32,
    /// The event loop it runs, 0 once it is over.
    wait: usize,
    over: Option<qt::Tracked>,
    action: i32,
}

static DRAGGED: Mutex<Option<Dragged>> = Mutex::new(None);

/// Tell the frontend what the drag shows at the pointer, which Qt would give to Windows.
unsafe fn show_drag(drag: *const c_void) -> Result<(), String> {
    const GUI: &str = "Qt5Gui.dll";
    type Value = [u64; 8];
    let picture: unsafe extern "C" fn(*const c_void, *mut Value) -> *const c_void =
        qt::bind_dyn(GUI, "?pixmap@QDrag@@QEBA?AVQPixmap@@XZ")?;
    let pointer: unsafe extern "C" fn(*const c_void, *mut Value, i32) -> *const c_void =
        qt::bind_dyn(
            GUI,
            "?dragCursor@QDrag@@QEBA?AVQPixmap@@W4DropAction@Qt@@@Z",
        )?;
    let hot_spot: unsafe extern "C" fn(*const c_void, *mut [i32; 2]) -> *const c_void =
        qt::bind_dyn(GUI, "?hotSpot@QDrag@@QEBA?AVQPoint@@XZ")?;
    let free: unsafe extern "C" fn(*mut Value) = qt::bind_dyn(GUI, "??1QPixmap@@UEAA@XZ")?;
    let (mut spot, mut pair) = ([0; 2], [[0; 8]; 2]);
    // SAFETY: members of the live drag, each into a value of its own that is destroyed after use.
    let [(size, mut pixels), (own, more)] = unsafe {
        hot_spot(drag, &mut spot);
        picture(drag, &mut pair[0]);
        pointer(drag, &mut pair[1], 1);
        let read = pair
            .each_ref()
            .map(|p| crate::input_config::pixels(p.as_ptr().cast()));
        for value in &mut pair {
            free(value);
        }
        let [picture, pointer] = read;
        [picture?, pointer?]
    };
    pixels.extend(more);
    let sizes = [size, own].map(|s| s.map(|n| n as u16));
    line(format_args!(
        "plugin drag: picture and pointer {sizes:?}, held at {spot:?}"
    ));
    luau::reply(
        0,
        Message::PluginDragLook {
            spot,
            sizes,
            pixels: &pixels,
        },
    );
    Ok(())
}

/// `QDrag::exec` follows the real mouse button over the engine's own window, which never sees it.
/// This one waits until the frontend's mouse events have ended the drag.
unsafe extern "C" fn drag_exec(drag: *mut c_void, actions: i32) -> i32 {
    // Qt takes no second one either. Nobody would end the first any more.
    if DRAGGED.lock().unwrap().is_some() {
        return 0;
    }
    // SAFETY: a live QDrag.
    let [source, data] =
        unsafe { [(gui().drag_source)(drag), (gui().drag_data)(drag)] }.map(|p| p as usize);
    let begin = |wait| {
        *DRAGGED.lock().unwrap() = Some(Dragged {
            source,
            data,
            actions,
            wait,
            over: None,
            action: 0,
        });
        if crate::headless::no_shell() {
            // The input script may already have released the button before Qt got here.
            if HELD.load(Relaxed) & 1 == 0 {
                let _ = qt::on_main(|| end_drag(None));
            }
            return;
        }
        // SAFETY: as above.
        if let Err(e) = unsafe { show_drag(drag) } {
            line(format_args!("plugin drag: {e}"));
        }
        luau::reply(0, Message::PluginDrag(true));
    };
    if wait_in_loop(begin).is_none() {
        return 0;
    }
    if !crate::headless::no_shell() {
        luau::reply(0, Message::PluginDrag(false));
    }
    DRAGGED.lock().unwrap().take().map_or(0, |d| d.action)
}

/// `QDropEvent::source`, which tells a plugin's drag from an asset's, knows only the drag that Qt's
/// own `QDrag::exec` runs.
unsafe extern "C" fn drop_source(event: *mut c_void) -> *mut c_void {
    if let Some(d) = &*DRAGGED.lock().unwrap() {
        return d.source as _;
    }
    // SAFETY: the genuine function, which `consider` keeps before anything calls this one.
    unsafe {
        let genuine: unsafe extern "C" fn(*mut c_void) -> *mut c_void =
            std::mem::transmute(SOURCE.load(Relaxed));
        genuine(event)
    }
}

/// End the drag with what is under the pointer, or without a drop. Main thread.
fn end_drag(drop: Option<(usize, PointF, i32)>) {
    let g = gui();
    let mut dragged = DRAGGED.lock().unwrap();
    let Some((data, actions, wait, over)) = dragged.as_mut().filter(|d| d.wait != 0).map(|d| {
        (
            d.data,
            d.actions,
            std::mem::take(&mut d.wait),
            d.over.take().and_then(|w| w.live()),
        )
    }) else {
        return;
    };
    std::mem::drop(dragged);
    let mut event = [0u64; 32];
    let e = event.as_mut_ptr() as *mut c_void;
    if let Some(over) = over {
        // SAFETY: a stack-built event for a live widget; QDropEvent's drop action is at 0x34.
        let action = unsafe {
            match drop.filter(|d| d.0 == over) {
                Some((_, at, mods)) => (g.drop_new)(e, &at, actions, data as _, 0, mods, 63),
                None => (g.drag_leave)(e),
            };
            (g.send_event)(over as _, e);
            let accepted = *(e as *const u8).add(18) & 4 != 0;
            let action = *(e as *const i32).add(13);
            drop_event(e);
            if drop.is_some() && accepted {
                action
            } else {
                0
            }
        };
        if let Some(d) = &mut *DRAGGED.lock().unwrap() {
            d.action = action;
        }
    }
    // SAFETY: the event loop `drag_exec` is running.
    unsafe { (g.loop_exit)(wait as _, 0) };
}

// VirtualInputManager sends mouse events to one window. Without a desktop,
// nobody tells the previous window when the pointer or keyboard leaves it.
// Both start in the viewport (zero).
static OVER: AtomicUsize = AtomicUsize::new(0);
static FOCUSED: AtomicUsize = AtomicUsize::new(0);

fn window_event(hwnd: usize, event: PluginInputEvent<'_>) {
    let hwnd = if hwnd == 0 {
        frame::window(&frame::active_viewport()).unwrap_or_default()
    } else {
        hwnd
    };
    let w = qt::find(hwnd);
    if w != 0 {
        let _ = input(w, event, "");
    }
}

pub fn focus_window(next: usize) {
    use PluginInputEvent::Focus;
    let focused = FOCUSED.swap(next, Relaxed);
    if focused != next {
        window_event(focused, Focus(false));
        window_event(next, Focus(true));
    }
}

pub fn virtual_window(panel: String, click: bool) -> bool {
    let next = if panel.is_empty() {
        0
    } else {
        let Some(hwnd) = frame::window(&Target::Widget(panel)) else {
            return false;
        };
        hwnd
    };
    let over = OVER.swap(next, Relaxed);
    if over == next && (!click || FOCUSED.load(Relaxed) == next) {
        return false;
    }
    let _ = qt::on_main(move || {
        if over != next {
            window_event(over, PluginInputEvent::Leave);
        }
        if click {
            focus_window(next);
        }
    });
    true
}

pub fn hidden_panel(w: usize) {
    use PluginInputEvent::{Focus, Leave};
    for (slot, event) in [(&OVER, Leave), (&FOCUSED, Focus(false))] {
        let h = slot.load(Relaxed);
        if h != 0 && qt::find(h) == w && slot.compare_exchange(h, 0, Relaxed, Relaxed).is_ok() {
            let _ = input(w, event, "");
            if matches!(event, Focus(false)) {
                crate::headless::focus();
            }
        }
    }
}

/// VirtualInputManager handles the panel's own mouse events. StartDrag uses the native
/// mouse button and its own event loop, even when there is no window.
pub fn virtual_drag(panel: String, x: f32, y: f32, state: u8) -> bool {
    if state == 0 {
        HELD.fetch_or(1, Relaxed);
        return false;
    }
    let up = state == 2;
    if up {
        HELD.fetch_and(!1, Relaxed);
    }
    if DRAGGED.lock().unwrap().is_none() {
        return false;
    }
    let target = if panel.is_empty() {
        frame::active_viewport()
    } else {
        Target::Widget(panel)
    };
    let _ = qt::on_main(move || {
        let w = frame::window(&target).map(qt::find).unwrap_or(0);
        if w == 0 {
            end_drag(None);
        } else {
            drag_to(w, x, y, 0, up, false);
        }
    });
    true
}

/// The mouse as the drag's own events while one is on. Is that all there is to do?
fn drag_input(w: usize, event: PluginInputEvent<'_>) -> bool {
    let (x, y, mods, end) = match event {
        PluginInputEvent::Pointer { x, y, mods, .. } => (x, y, mods, false),
        PluginInputEvent::Button {
            x,
            y,
            button: 0,
            down: false,
            mods,
        } => (x, y, mods, true),
        PluginInputEvent::Leave => (0., 0., 0, false),
        _ => return false,
    };
    drag_to(w, x, y, mods, end, matches!(event, PluginInputEvent::Leave))
}

fn drag_to(w: usize, x: f32, y: f32, mods: u8, end: bool, left: bool) -> bool {
    let g = gui();
    // The release that ended it comes to the panel it began in too, as an ordinary one.
    let Some((data, actions, over)) = (DRAGGED.lock().unwrap().as_ref())
        .filter(|d| d.wait != 0)
        .map(|d| (d.data, d.actions, d.over.as_ref().and_then(|w| w.live())))
    else {
        return false;
    };
    let mods = i32::from(mods & 0x1F) << 25;
    let at = [x as i32, y as i32];
    let send = |to: usize, new: &dyn Fn(*mut c_void)| {
        let mut event = [0u64; 32];
        let e = event.as_mut_ptr() as *mut c_void;
        new(e);
        // SAFETY: a stack-built event delivered synchronously to a live widget.
        unsafe {
            (g.send_event)(to as _, e);
            drop_event(e);
        }
    };
    if over != Some(w) || left {
        if let Some(old) = over {
            send(old, &|e| unsafe {
                (g.drag_leave)(e);
            });
        }
        if !left {
            send(w, &|e| unsafe {
                (g.drag_enter)(e, &at, actions, data as _, 1, mods);
            });
        }
        let over = (!left).then(|| qt::track(w).ok()).flatten();
        if let Some(d) = &mut *DRAGGED.lock().unwrap() {
            d.over = over;
        }
    }
    if end {
        end_drag(Some((w, [f64::from(x), f64::from(y)], mods)));
    } else if !left {
        send(w, &|e| unsafe {
            (g.drag_move)(e, &at, actions, data as _, 1, mods, 61);
        });
    }
    true
}

/// How many of Studio's functions wait in `wait_in_loop`.
static WAITING: AtomicUsize = AtomicUsize::new(0);

/// Nobody quits ordinary Studio while a menu or a drag is on. The function of Studio's that began it
/// waits on the main thread with objects of the place, so it has to return before the place goes.
pub fn end_waits() {
    if WAITING.load(Acquire) == 0 {
        return;
    }
    let _ = qt::on_main(|| {
        end_drag(None);
        leave_menus();
    });
    let asked = Instant::now();
    while WAITING.load(Acquire) != 0 && asked.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Run an event loop, handed to `begin` first, until something ends it. Main thread.
fn wait_in_loop(begin: impl FnOnce(usize)) -> Option<()> {
    let g = gui();
    let wait = qt::malloc(64).ok()?;
    WAITING.fetch_add(1, AcqRel);
    let _over = crate::luau::Defer(|| {
        WAITING.fetch_sub(1, AcqRel);
    });
    // SAFETY: a QEventLoop (a QObject) constructed in place, and destroyed and freed by the runtime
    // that allocated it once it has returned.
    unsafe {
        std::ptr::write_bytes(wait as *mut u8, 0, 64);
        (g.loop_new)(wait, std::ptr::null_mut());
        begin(wait as usize);
        (g.loop_exec)(wait, 0);
        (g.loop_drop)(wait);
        (g.free)(wait);
    }
    Some(())
}

/// An input on its way to the widget `hwnd`.
pub struct Input {
    pub request: u64,
    pub target: Target,
    hwnd: usize,
    /// Without its text.
    pub event: PluginInputEvent<'static>,
    pub text: String,
    play: bool,
    pending: Option<(u64, u8)>,
}

/// Deliver an input as soon as those before it are through. Main thread.
pub fn send_input(input: Input) {
    let play = input.play;
    let Some(input) = (if play {
        Some(input)
    } else {
        frame::in_order(input)
    }) else {
        return;
    };
    if !play {
        frame::ensure_visible(&input.target);
    }
    let w = qt::find(input.hwnd);
    let sent = if w == 0 {
        Err("the widget is gone".into())
    } else {
        self::input(w, input.event, &input.text)
    };
    if let Some((seq, skip)) = input.pending {
        let click = matches!(input.target, Target::Widget(_))
            && matches!(input.event, PluginInputEvent::Button { .. });
        let (skip, hold_keys_ms) = match sent {
            Ok(()) => (skip, if click { 25 } else { 0 }),
            Err(_) => (0, 0),
        };
        frame::finish_input(&input.target, seq, skip, hold_keys_ms);
    }
    if let Err(e) = sent {
        luau::fail(input.request, &e);
    }
}

/// The mouse buttons that the frontend holds down over the engine's widgets, by `Qt::MouseButton`.
static HELD: AtomicU8 = AtomicU8::new(0);

/// `Plugin:StartDrag` works only while a mouse button is down (0x30da6b0). The frontend's may be up
/// again by the time the engine comes to it.
unsafe extern "system" fn async_key_state(vk: i32) -> i16 {
    if matches!(vk, 1 | 2) && HELD.load(Relaxed) & vk as u8 != 0 {
        return i16::MIN;
    }
    // SAFETY: the genuine function, which `consider` keeps before anything calls this one.
    unsafe {
        let genuine: unsafe extern "system" fn(i32) -> i16 =
            std::mem::transmute(KEY_STATE.load(Relaxed));
        genuine(vk)
    }
}

/// The widget the pointer is in.
static INSIDE: AtomicUsize = AtomicUsize::new(0);

/// Deliver one input event to the native widget `w`. Main thread.
pub(super) fn input(w: usize, event: PluginInputEvent<'_>, text: &str) -> Result<(), String> {
    if drag_input(w, event) {
        return Ok(());
    }
    let g = gui();
    let tracked = matches!(event, PluginInputEvent::Focus(true))
        .then(|| qt::track(w))
        .transpose()?;
    let qmods = |m: u8| i32::from(m & 0x1F) << 25;
    let send = |init: &mut dyn FnMut(*mut c_void)| -> Result<(), String> {
        if tracked.as_ref().is_some_and(|o| !o.is(w)) {
            return Err("the widget is gone".into());
        }
        let mut buf = [0u64; 32];
        let e = buf.as_mut_ptr() as *mut c_void;
        init(e);
        // SAFETY: stack-built QEvent subclass delivered synchronously, then destroyed in place.
        unsafe {
            (g.send_event)(w as _, e);
            drop_event(e);
        }
        Ok(())
    };
    let mouse = |kind: i32, x: f32, y: f32, button: i32, buttons: i32, m: u8| {
        let local = [f64::from(x), f64::from(y)];
        let mut global = [0i32; 2];
        let at = [x as i32, y as i32];
        // SAFETY: a live widget; QPoint returned through a hidden slot.
        unsafe { (g.map_to_global)(w as _, &mut global, &at) };
        let screen = [
            f64::from(global[0]) + local[0].fract(),
            f64::from(global[1]) + local[1].fract(),
        ];
        send(&mut |e| unsafe {
            (g.mouse_new)(e, kind, &local, &local, &screen, button, buttons, qmods(m));
        })
    };
    let key = |kind: i32, code: i32, m: u8, scan: u16, vk: u16, text: &str, repeat: bool| {
        qt::with_string(text, |s| {
            send(&mut |e| unsafe {
                (g.key_new)(
                    e,
                    kind,
                    code,
                    qmods(m),
                    u32::from(scan),
                    u32::from(vk),
                    0,
                    s,
                    repeat,
                    1,
                );
            })
        })?
    };
    match event {
        // Qt's Enter comes first. A game shows its pointer from then until the Leave.
        PluginInputEvent::Pointer { .. } | PluginInputEvent::Button { .. }
            if INSIDE.swap(w, Relaxed) != w =>
        {
            send(&mut |e| unsafe {
                (g.event_new)(e, 10);
            })?;
        }
        PluginInputEvent::Leave => INSIDE.store(0, Relaxed),
        _ => {}
    }
    match event {
        PluginInputEvent::Pointer {
            x,
            y,
            buttons,
            mods,
        } => mouse(5, x, y, 0, i32::from(buttons & 0x1F), mods),
        PluginInputEvent::Button {
            x,
            y,
            button,
            down,
            mods,
        } => {
            let b = 1 << button.min(4);
            if down {
                HELD.fetch_or(b as u8, Relaxed);
            } else {
                HELD.fetch_and(!b as u8, Relaxed);
            }
            mouse(
                if down { 2 } else { 3 },
                x,
                y,
                b,
                if down { b } else { 0 },
                mods,
            )
        }
        PluginInputEvent::Wheel { x, y, dx, dy, mods } => {
            let local = [f64::from(x), f64::from(y)];
            let angle = |d: f32| (d * 120.0).round() as i32 as u32 as u64;
            let delta = angle(dx) | angle(dy) << 32;
            send(&mut |e| unsafe {
                (g.wheel_new)(e, &local, &local, 0, delta, 0, qmods(mods), 0, false, 0);
            })
        }
        PluginInputEvent::Key {
            vk,
            scan,
            down,
            repeat,
            mods,
            ..
        } => {
            // qwindows!QWindowsKeyMapper (0x18a86): prefer the layout's
            // character to the virtual key, even for the number row.
            let code = match vk {
                0x09 if mods & 1 != 0 => 0x0100_0002,     // Backtab
                0x0D if scan & 0x100 != 0 => 0x0100_0005, // the keypad's Enter
                _ => text
                    .encode_utf16()
                    .next()
                    .filter(|&ch| ch >= 0x20 && ch != 0x7f)
                    .map_or_else(|| qt_key(vk), |ch| (g.key_upper)(u32::from(ch)) as i32),
            };
            key(if down { 6 } else { 7 }, code, mods, scan, vk, text, repeat)
        }
        // As an input method enters or composes it (`QEngineWidget::inputMethodEvent`, 0x86d18c0).
        PluginInputEvent::Text(_) => qt::with_string("", |none| {
            qt::with_string(text, |s| {
                send(&mut |e| unsafe {
                    (g.ime_new)(e, none, &qt::empty_list().cast());
                    (g.ime_commit)(e, s, 0, 0);
                })
            })
        })??,
        PluginInputEvent::Compose(_) => {
            // Its one attribute: a Cursor behind the text.
            let end = text.encode_utf16().count() as i32;
            let cursor = [1, end, 1, 0, 0, 0, 0, 0];
            let list = qt::static_list(&cursor);
            qt::with_string(text, |s| {
                send(&mut |e| unsafe {
                    (g.ime_new)(e, s, &(&raw const list).cast_mut().cast());
                })
            })?
        }
        PluginInputEvent::Focus(on) => {
            if on {
                // SAFETY: a live widget; Qt::OtherFocusReason.
                unsafe { (g.set_focus)(w as _, 7) };
            }
            send(&mut |e| unsafe {
                (g.focus_new)(e, if on { 8 } else { 9 }, 7);
            })
        }
        PluginInputEvent::Leave => send(&mut |e| unsafe {
            (g.event_new)(e, 11);
        }),
    }
}

// ---------------------------------------------------------------------------------------
// Menus.

static POPUP: AtomicUsize = AtomicUsize::new(0);
static EXEC: AtomicUsize = AtomicUsize::new(0);
static CLEAR: AtomicUsize = AtomicUsize::new(0);
static KEY_STATE: AtomicUsize = AtomicUsize::new(0);
static MICRO_FOCUS: AtomicUsize = AtomicUsize::new(0);
static DRAG: AtomicUsize = AtomicUsize::new(0);
static SOURCE: AtomicUsize = AtomicUsize::new(0);
static SAVE_PANELS: AtomicUsize = AtomicUsize::new(0);
static PANEL_VISIBLE: AtomicUsize = AtomicUsize::new(0);
static SETTING: AtomicUsize = AtomicUsize::new(0);
const DRAG_SYMBOL: &str = "?exec@QDrag@@QEAA?AW4DropAction@Qt@@V?$QFlags@W4DropAction@Qt@@@@@Z";
const POPUP_SYMBOL: &str = "?popup@QMenu@@QEAAXAEBVQPoint@@PEAVQAction@@@Z";
const EXEC_SYMBOL: &str = "?exec@QMenu@@QEAAPEAVQAction@@AEBVQPoint@@PEAV2@@Z";
const CLEAR_SYMBOL: &str = "?clear@QMenu@@QEAAXXZ";
const MICRO_FOCUS_SYMBOL: &str = "?updateMicroFocus@QWidget@@IEAAXXZ";
const SAVE_PANELS_SYMBOL: &str =
    "?saveStateToDevice@DockPanelManager@Qtitan@@QEAA_NPEAVQIODevice@@@Z";
const SETTING_SYMBOL: &str = "?value@QSettings@@QEBA?AVQVariant@@AEBVQString@@AEBV2@@Z";

/// Redirect the host's `QMenu::popup`, `QMenu::exec`, `QMenu::clear`, `QDrag::exec`,
/// `QDropEvent::source`, `QWidget::updateMicroFocus`, `DockPanelManager::saveStateToDevice`,
/// `QSettings::value` and `GetAsyncKeyState`.
///
/// # Safety
/// `module` is a mapped image with bound imports.
pub unsafe fn consider(module: *const u8, path: &str) {
    // SAFETY: caller contract.
    unsafe { park::consider(module, path) };
    if !crate::is_host_path(path) {
        return;
    }
    for (dll, symbol, hook, genuine) in [
        (
            "Qt5Widgets.dll",
            POPUP_SYMBOL,
            popup as *const () as usize,
            &POPUP,
        ),
        (
            "Qt5Widgets.dll",
            EXEC_SYMBOL,
            exec as *const () as usize,
            &EXEC,
        ),
        (
            "Qt5Widgets.dll",
            CLEAR_SYMBOL,
            clear as *const () as usize,
            &CLEAR,
        ),
        (
            "Qt5Gui.dll",
            DRAG_SYMBOL,
            drag_exec as *const () as usize,
            &DRAG,
        ),
        (
            "Qt5Gui.dll",
            "?source@QDropEvent@@QEBAPEAVQObject@@XZ",
            drop_source as *const () as usize,
            &SOURCE,
        ),
        (
            "Qt5Widgets.dll",
            MICRO_FOCUS_SYMBOL,
            micro_focus as *const () as usize,
            &MICRO_FOCUS,
        ),
        (
            "QtitanDocking.dll",
            "?setPanelVisible@DockWidgetPanel@Qtitan@@QEAAX_N@Z",
            panel_visible as *const () as usize,
            &PANEL_VISIBLE,
        ),
        (
            "QtitanDocking.dll",
            SAVE_PANELS_SYMBOL,
            save_panels as *const () as usize,
            &SAVE_PANELS,
        ),
        (
            "Qt5Core.dll",
            SETTING_SYMBOL,
            setting as *const () as usize,
            &SETTING,
        ),
        (
            "USER32.dll",
            "GetAsyncKeyState",
            async_key_state as *const () as usize,
            &KEY_STATE,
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

// A new Left dock can land in a hidden tab group. Studio sees no Show event
// and writes Enabled=false back to the plugin before CreateDockWidgetPluginGui returns.
unsafe extern "C-unwind" fn panel_visible(panel: usize, show: bool) {
    let _ours = crate::trace::Ours;
    let dock = (show && crate::headless::no_shell())
        .then(|| qt::track(panel).ok())
        .flatten();
    // SAFETY: the original DockWidgetPanel::setPanelVisible, on the Qt thread.
    let original: unsafe extern "C-unwind" fn(usize, bool) =
        unsafe { std::mem::transmute(PANEL_VISIBLE.load(Relaxed)) };
    unsafe { original(panel, show) };
    if let Some(panel) = dock.and_then(|d| d.live()) {
        qt::show_dock_tab(panel);
    }
}

/// The engine keeps where a test's panels were, too (0x88e8c30), but not their places: a panel that
/// was open is closed in the next test and there again in the one after. So nothing is kept.
unsafe extern "C-unwind" fn save_panels(manager: *mut c_void, to: *mut c_void) -> bool {
    let _ours = crate::trace::Ours;
    if crate::qt::object_name(to as usize).is_ok_and(|n| n.contains("StudioGameStateType_Play")) {
        return true;
    }
    // SAFETY: the export this hook stands for, with its own arguments.
    unsafe {
        let genuine: unsafe extern "C-unwind" fn(*mut c_void, *mut c_void) -> bool =
            std::mem::transmute(SAVE_PANELS.load(Relaxed));
        genuine(manager, to)
    }
}

/// Nor is what Studio itself kept of them read (0x88e1ef0).
unsafe extern "C" fn setting(
    settings: *const c_void,
    out: *mut [usize; 2],
    key: *const c_void,
    default: *const c_void,
) -> *mut [usize; 2] {
    // SAFETY: a live `const QString&`, and the export this hook stands for with its own arguments.
    unsafe {
        let name = crate::qt::borrowed(key);
        if name.ends_with("/play_") || name.ends_with("/pserv_") {
            // QVariant()
            out.write([0, 1 << 31]);
            return out;
        }
        let genuine: unsafe extern "C" fn(
            *const c_void,
            *mut [usize; 2],
            *const c_void,
            *const c_void,
        ) -> *mut [usize; 2] = std::mem::transmute(SETTING.load(Relaxed));
        genuine(settings, out, key, default)
    }
}

/// `QEngineWidget::onLuaTextboxFocusChanged` (0x86d23f0) ends with this: a TextBox gained or
/// lost the focus.
unsafe extern "C-unwind" fn micro_focus(w: *mut c_void) {
    let _ours = crate::trace::Ours;
    let target = frame::target(w as usize);
    // SAFETY: a live widget with the genuine export's signature; its vtable's slot 43 is
    // `inputMethodQuery` (0x86d1bb0), which answers ImEnabled with a bool and
    // ImCursorRectangle with a QRectF.
    unsafe {
        let genuine: unsafe extern "C-unwind" fn(*mut c_void) =
            std::mem::transmute(MICRO_FOCUS.load(Relaxed));
        genuine(w);
        let Some(target) = target else { return };
        let query: unsafe extern "C-unwind" fn(*mut c_void, *mut [u64; 2], i32) -> *mut c_void =
            std::mem::transmute(*(*(w as *const *const usize)).add(43));
        let g = gui();
        let mut on = [0u64; 2];
        query(w, &mut on, 1);
        let area = (on[0] as u8 != 0).then(|| {
            let (mut rect, mut variant) = ([0f64; 4], [0u64; 2]);
            query(w, &mut variant, 2);
            (g.to_rect)(&variant, &mut rect);
            (g.variant_drop)(&mut variant);
            rect.map(|v| v as f32)
        });
        match &target {
            Target::Widget(id) => luau::reply(0, Message::PluginTextFocus { id, area }),
            view if *view == frame::active_viewport() => luau::reply(0, Message::TextFocus(area)),
            _ => {}
        }
    }
}

/// A menu announced to the frontend: its items' actions, the event loop its `exec` runs
/// (0 for `popup`) and the menu a submenu belongs to. A plugin can open one over another, or the
/// same one again. The newest is last.
struct Shown {
    menu: qt::Tracked,
    actions: Vec<qt::Tracked>,
    wait: usize,
    top: usize,
    chosen: Option<qt::Tracked>,
}

static MENUS: Mutex<Vec<Shown>> = Mutex::new(Vec::new());

/// Send `PluginMenuShown` for `menu` and its submenus, submenus first, but for those already `told`: a
/// plugin can put a menu into several others and into itself. Main thread.
fn announce(menu: usize, top: usize, wait: usize, told: &mut HashSet<usize>) {
    told.insert(menu);
    let g = gui();
    let actions: Vec<usize> = qt::widget_actions(menu)
        .unwrap_or_default()
        .into_iter()
        .filter(|&a| unsafe { (g.is_visible)(a as _) })
        .collect();
    let mut texts = Vec::new();
    let mut items = Vec::new();
    for &a in &actions {
        let (text, enabled) = qt::action_state(a).unwrap_or_default();
        // SAFETY: const members of a live QAction.
        let (separator, checkable, checked, sub) = unsafe {
            let p = a as *mut c_void;
            (
                (g.is_separator)(p),
                (g.is_checkable)(p),
                (g.is_checked)(p),
                (g.submenu)(p) as usize,
            )
        };
        if sub != 0 && !told.contains(&sub) {
            announce(sub, top, 0, told);
        }
        texts.push((text, qt::action_shortcut(a).unwrap_or_default()));
        items.push((
            enabled,
            checkable.then_some(checked),
            separator,
            (sub != 0).then_some(sub as u64),
        ));
    }
    let items: Vec<_> = items
        .iter()
        .zip(&texts)
        .map(
            |(&(enabled, checked, separator, submenu), (text, shortcut))| PluginMenuItem {
                text,
                shortcut,
                enabled,
                checked,
                separator,
                submenu,
            },
        )
        .collect();
    let track = |obj| qt::track(obj).unwrap_or_else(|e| crate::trace::fault(code::QT, &e));
    let mut menus = MENUS.lock().unwrap();
    let other_call = |s: &Shown| s.wait != 0 && s.wait != wait;
    menus.retain(|s| s.menu.live().is_some() && (!s.menu.is(menu) || other_call(s)));
    menus.push(Shown {
        menu: track(menu),
        actions: actions.into_iter().map(track).collect(),
        wait,
        top,
        chosen: None,
    });
    drop(menus);
    line(format_args!(
        "menu: {menu:#x} shown with {} items ({})",
        items.len(),
        if wait != 0 {
            "exec"
        } else {
            "popup or submenu"
        }
    ));
    luau::reply(
        0,
        Message::PluginMenuShown {
            menu: menu as u64,
            items: Batch::Borrowed(&items),
        },
    );
}

unsafe extern "C" fn popup(menu: *mut c_void, _: *const [i32; 2], _: *mut c_void) {
    announce(menu as usize, menu as usize, 0, &mut HashSet::new());
    frame::hold(SETTLE_MS);
}

/// `QMenu::exec`: announce the menu, then run an event loop until the frontend chooses, as
/// the genuine modal loop does, and return the chosen action.
unsafe extern "C" fn exec(menu: *mut c_void, _: *const [i32; 2], _: *mut c_void) -> *mut c_void {
    // Nobody is left to choose from it, and the answered dialog below would wait for it.
    if crate::file_dialog::answered() {
        return std::ptr::null_mut();
    }
    let g = gui();
    let mut own = 0;
    // The loop ends at `choose`, or when the plugin destroys the menu.
    let ran = wait_in_loop(|wait| {
        own = wait;
        let mut connection = 0;
        // SAFETY: two live objects, a signal and a slot of theirs. The connection goes with either.
        unsafe {
            let (gone, quit) = (c"2destroyed()", c"1quit()");
            (g.connect)(
                &mut connection,
                menu,
                gone.as_ptr(),
                wait as _,
                quit.as_ptr(),
                1,
            );
            (g.connection_drop)(&mut connection);
        }
        announce(menu as usize, menu as usize, wait, &mut HashSet::new());
        frame::hold(SETTLE_MS);
    });
    if ran.is_none() {
        return std::ptr::null_mut();
    }
    let mut menus = MENUS.lock().unwrap();
    let chosen = menus
        .iter()
        .find(|s| s.wait == own)
        .and_then(|s| s.chosen.as_ref()?.live())
        .unwrap_or(0);
    // Qt never ends an earlier call for the same menu, nor anything that waits below that.
    let earlier: Vec<_> = (menus.iter())
        .filter(|s| s.top == menu as usize && s.wait != 0 && s.wait != own)
        .map(|s| s.wait)
        .collect();
    menus.retain(|s| s.top != menu as usize);
    let below = (menus.iter().rev())
        .filter(|s| s.wait != 0 && s.chosen.is_none())
        .find_map(|s| Some((s.menu.live()?, s.wait)));
    drop(menus);
    for wait in earlier {
        // SAFETY: the event loop another `exec` is running; it takes itself off the list.
        unsafe { (g.loop_exit)(wait as _, 0) };
    }
    if let Some((menu, wait)) = below {
        announce(menu, menu, wait, &mut HashSet::new());
    } else {
        let items = Batch::Borrowed(&[]);
        luau::reply(0, Message::PluginMenuShown { menu: 0, items });
    }
    chosen as *mut c_void
}

/// `QMenu::clear` deletes the entries that belong to the menu. In a menu that a plugin put into
/// itself, the menu's own entry is one of them, and Qt reads it when the menu is put into another.
unsafe extern "C-unwind" fn clear(menu: *mut c_void) {
    let g = gui();
    // SAFETY: a live QMenu and its own action, on the main thread; the original import.
    unsafe {
        (g.remove_action)(menu, (g.menu_action)(menu));
        let genuine: unsafe extern "C-unwind" fn(*mut c_void) =
            std::mem::transmute(CLEAR.load(Relaxed));
        genuine(menu)
    }
}

/// Close every menu, as a click elsewhere does. Main thread.
pub(crate) fn leave_menus() {
    let menus = std::mem::take(&mut *MENUS.lock().unwrap());
    for s in menus.iter().rev() {
        if s.wait != 0 {
            // SAFETY: the event loop an `exec` is running, which was on the list until now.
            unsafe { (gui().loop_exit)(s.wait as _, 0) };
        } else if s.menu.is(s.top) {
            // SAFETY: a live QMenu; the signal Qt emits when a shown menu closes.
            unsafe { (gui().about_to_hide)(s.top as _) };
        }
    }
}

/// `ChoosePluginMenuItem`: resume the menu's `exec` with the item's action, or trigger it
/// for a `popup` menu; `None` closes every menu. Main thread.
fn choose(menu: usize, index: Option<u32>) -> Result<(), String> {
    let Some(i) = index else {
        leave_menus();
        return Ok(());
    };
    let g = gui();
    let mut menus = MENUS.lock().unwrap();
    let shown = (menus.iter_mut().rev())
        .find(|s| s.menu.is(menu))
        .ok_or_else(|| format!("menu {menu:#x} is not shown"))?;
    if i as usize >= shown.actions.len() {
        return Err(format!("menu {menu:#x} has no item {i}"));
    }
    let (action, top) = (shown.actions.swap_remove(i as usize), shown.top);
    let root = (menus.iter_mut().rev())
        .find(|s| s.menu.is(top) && s.top == top)
        .ok_or("menu closed")?;
    let wait = root.wait;
    if wait != 0 {
        root.chosen = Some(action);
        drop(menus);
        // SAFETY: the event loop `exec` is running.
        unsafe { (g.loop_exit)(wait as _, 0) };
        return Ok(());
    }
    let menu = qt::track(top)?;
    menus.retain(|s| s.top != top);
    drop(menus);
    // SAFETY: live QMenu and QAction objects; the signals Qt emits when a shown menu is used.
    unsafe {
        if let Some(a) = action.live() {
            (g.triggered)(top as _, a as _);
            if action.is(a) {
                qt::activate(a)?;
            }
        }
        if menu.is(top) {
            (g.about_to_hide)(top as _);
        }
    }
    Ok(())
}

pub(crate) fn note_main_thread() {
    park::note_main_thread();
}

/// Whether Studio's window has its 3D view.
pub(crate) fn has_view() -> bool {
    park::MAIN_TID.load(std::sync::atomic::Ordering::Relaxed) != 0
}

pub(crate) fn note_present() {
    park::note_present();
}

pub(crate) fn unpark_for(ms: u64) {
    park::unpark_for(ms);
}

/// Whether the engine was asked to end, from the moment it hears of it.
pub(crate) fn shutting_down() -> bool {
    park::shutting_down()
}

pub(crate) fn unpark_now() {
    park::unpark();
}

pub(crate) fn bump_collect() {
    park::bump_collect();
}

pub(crate) unsafe fn park_wait_single(genuine: usize, handle: *mut c_void, timeout: u32) -> u32 {
    unsafe { park::wait_single(genuine, handle, timeout) }
}

pub(crate) use park::{
    LONG_COPY_MS, copy_again, copy_gives_way, early_recovery, edited, saved, worked,
};

// Qt rounds to seconds. Give recovery a distinct period just past Studio's five-minute
// minimum between default saves in case a Studio version ignores early requests.
pub(crate) const RECOVERY_MS: u32 = 301_000;

mod park {
    use crate::beat;
    use crate::frame::{self, Target};
    use crate::iat::{Redirect, redirect};
    use crate::sockets;
    use crate::speed::Speed;
    use crate::trace::line;
    use core::ffi::c_void;
    use renium_ipc::Message;
    use std::collections::VecDeque;
    use std::mem::ManuallyDrop;
    use std::net::TcpStream;
    use std::os::windows::io::FromRawSocket;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};
    use std::sync::{Arc, Mutex, OnceLock};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{
        ERROR_TIMEOUT, GetLastError, HANDLE, HWND, POINT, SetLastError, WAIT_FAILED, WAIT_OBJECT_0,
        WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Networking::WinSock::{FD_SET, TIMEVAL};
    use windows_sys::Win32::System::LibraryLoader::{
        GetModuleHandleA, GetModuleHandleW, GetProcAddress,
    };
    use windows_sys::Win32::System::SystemInformation::{GetTickCount, GetTickCount64};
    use windows_sys::Win32::System::Threading::{
        CreateEventW, CreateThreadpoolWait, GetCurrentThreadId, INFINITE, PTP_CALLBACK_INSTANCE,
        PTP_WAIT, ResetEvent, SetEvent, TP_CALLBACK_ENVIRON_V3, WaitForMultipleObjects,
        WaitForMultipleObjectsEx,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowThreadProcessId, IsWindow, MSG, MWMO_ALERTABLE, MWMO_INPUTAVAILABLE, PM_REMOVE,
        PeekMessageW, PostMessageW, SendMessageW, USER_TIMER_MINIMUM, WM_TIMER, WM_USER,
    };

    const PARK_QUIET_MS: u64 = 150;
    /// Timers this long keep their due time while parked: Studio's autosave looks every minute,
    /// and the engine rarely stays awake that long.
    const LONG_TIMER_MS: u64 = 30_000;
    /// How long the engine stays awake for an autosave it may start. That takes a lock first (see
    /// `lock_try` in qt.rs), which keeps it awake for longer.
    const AUTOSAVE_MS: u64 = 500;
    const EARLY_COPY_MS: u64 = 5000;
    const MAX_PARKED_ADDRS: usize = 64;
    const QS_TIMER: u32 = 0x0010;

    static DEEP_PARKED: AtomicBool = AtomicBool::new(false);
    static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);
    pub(super) static MAIN_TID: AtomicU32 = AtomicU32::new(0);
    static LAST_PRESENT_MS: AtomicU64 = AtomicU64::new(0);
    static ACTIVE_UNTIL_MS: AtomicU64 = AtomicU64::new(0);
    /// When somebody last asked for something, here or over the web from this computer as `rbx` does.
    static LAST_WORK_MS: AtomicU64 = AtomicU64::new(0);
    /// When the place last changed, by `GetTickCount64`.
    static LAST_EDIT: AtomicU64 = AtomicU64::new(0);
    pub(crate) const LONG_COPY_MS: u64 = 400;
    /// Since when there are edits that no recovery copy has, 0 for none, and the same as the copy at
    /// work began.
    static UNCOPIED: AtomicU64 = AtomicU64::new(0);
    static UNCOPIED_BEFORE: AtomicU64 = AtomicU64::new(0);
    /// When the copy at work began, 0 if it can't wait any longer.
    static COPY_BEGAN: AtomicU64 = AtomicU64::new(0);
    static WAKE_EVENT: OnceLock<usize> = OnceLock::new();
    static COLLECT_GEN: AtomicU64 = AtomicU64::new(0);
    static SYNC_PARKED: AtomicUsize = AtomicUsize::new(0);
    /// Since when the main thread has been at work in a park, 0 while it waits.
    static AWAY: AtomicU64 = AtomicU64::new(0);
    const AWAY_MS: u64 = 250;
    /// `waker` looks at `AWAY` by itself.
    static WATCHED: AtomicBool = AtomicBool::new(false);
    static PARKED_ADDRS: [AtomicUsize; MAX_PARKED_ADDRS] =
        [const { AtomicUsize::new(0) }; MAX_PARKED_ADDRS];

    #[derive(Clone, Copy)]
    struct Timer {
        tid: u32,
        hwnd: usize,
        id: usize,
        elapse: u32,
        proc: usize,
        paused: bool,
        /// Windows does not know it, `peek_message` hands it out.
        own: bool,
        /// `clock_ms` when it was last started, and when it has to fire next.
        started: u64,
        due: u64,
    }
    static TIMERS: Mutex<Vec<Timer>> = Mutex::new(Vec::new());

    // Studio can mark the place before it starts the recovery timer. Under
    // the same lock as set_timer, remember the edit even if the timer is missing.
    fn request_copy(now: u64, timer: Option<&mut Timer>) {
        let _ = UNCOPIED.compare_exchange(0, now.max(1), Relaxed, Relaxed);
        if let Some(t) = timer {
            t.due = t.due.min(now + EARLY_COPY_MS);
        }
    }

    fn first_due(now: u64, elapse: u32, own: bool) -> u64 {
        if own
            && elapse == super::RECOVERY_MS
            && let since @ 1.. = UNCOPIED.load(Relaxed)
        {
            return since + EARLY_COPY_MS;
        }
        now + u64::from(elapse.max(USER_TIMER_MINIMUM))
    }

    /// Give a quick Save a chance to finish before making a recovery copy.
    /// Studio suspends recovery during Play, so request it now if a test is starting.
    pub(crate) fn early_recovery(before_play: bool) {
        if !crate::headless::no_shell() || !crate::luau::dirty() {
            return;
        }
        let mut timers = TIMERS.lock().unwrap_or_else(|e| e.into_inner());
        let timer = timers
            .iter_mut()
            .find(|t| t.own && t.elapse == super::RECOVERY_MS);
        let now = clock_ms();
        if !before_play {
            request_copy(now, timer);
        } else if let Some(t) = timer
            && t.tid == current_tid()
            && crate::luau::NEEDS_COPY.swap(false, Relaxed)
        {
            t.due = now + u64::from(t.elapse);
            UNCOPIED.store(0, Relaxed);
            COPY_BEGAN.store(0, Relaxed);
            let (hwnd, id) = (t.hwnd, t.id);
            drop(timers);
            // Have Solo's copy in progress before recovery competes for Edit.
            if crate::luau::play_state() == renium_ipc::PlayState::Starting
                && matches!(crate::luau::play_mode(), renium_ipc::PlayMode::Solo)
            {
                crate::play_place::coming();
            }
            crate::worker::AFTER_EDIT.store(true, Release);
            // SAFETY: dispatch the timer on its own thread, outside the timer lock.
            unsafe { SendMessageW(hwnd as HWND, WM_TIMER, id, 0) };
        }
    }

    pub(crate) fn worked() {
        LAST_WORK_MS.store(clock_ms(), Relaxed);
    }

    pub(crate) fn edited() {
        // SAFETY: a plain question.
        LAST_EDIT.store(unsafe { GetTickCount64() }, Relaxed);
    }

    pub(crate) fn saved() {
        UNCOPIED.store(0, Relaxed);
    }

    /// Studio keeps the place for itself while it copies it, for seconds in a large one. A copy that
    /// takes longer than anybody would notice waits until nobody has worked for as long as the last one
    /// took. If that never comes, one is made the later the longer it takes: 5 s after the first edit at
    /// `LONG_COPY_MS`, 31 s at a second, two minutes at two, at the latest after Studio's own five minutes.
    fn copy_waits(now: u64) -> bool {
        let took = crate::worker::COPY_MS.load(Relaxed);
        took >= LONG_COPY_MS && !quiet_for(now, took.clamp(1000, 5000)) && !copy_overdue(now)
    }

    fn quiet_for(now: u64, ms: u64) -> bool {
        // SAFETY: a plain question.
        let edit = unsafe { GetTickCount64() }.saturating_sub(LAST_EDIT.load(Relaxed));
        now >= LAST_WORK_MS.load(Relaxed) + ms && edit >= ms
    }

    fn copy_overdue(now: u64) -> bool {
        let (took, since) = (crate::worker::COPY_MS.load(Relaxed), UNCOPIED.load(Relaxed));
        took >= LONG_COPY_MS && since != 0 && now >= since + (took * took / 32).min(300_000)
    }

    /// Whether somebody wants the place that a recovery copy has had for longer than `LONG_COPY_MS`.
    pub(crate) fn copy_gives_way() -> bool {
        let began = COPY_BEGAN.load(Relaxed);
        began != 0 && LAST_WORK_MS.load(Relaxed) >= began
    }

    #[test]
    fn only_long_copies_wait_and_never_for_ever() {
        let took = |ms| crate::worker::COPY_MS.store(ms, Relaxed);
        let now = clock_ms() + 1_000_000;
        LAST_WORK_MS.store(now - 10, Relaxed);
        request_copy(now - 5000, None);
        // The timer starts four seconds after the edit, with one second left.
        assert_eq!(first_due(now - 1000, super::RECOVERY_MS, true), now);
        took(LONG_COPY_MS - 1);
        assert!(!copy_waits(now), "nobody notices a short one");
        took(2000);
        assert!(copy_waits(now), "somebody works");
        LAST_EDIT.store(0, Relaxed);
        assert!(!copy_waits(now + 2000), "nobody works any more");
        LAST_WORK_MS.store(now + 300_000, Relaxed);
        assert!(copy_waits(now + 119_999));
        assert!(!copy_waits(now + 120_000), "125 s after the edit");
        took(LONG_COPY_MS);
        assert!(!copy_waits(now), "as soon as a short one");
        took(9000);
        assert!(copy_waits(now + 294_999));
        assert!(!copy_waits(now + 295_000), "never more than 5 minutes");
        took(0);
        saved();
    }

    /// The copy gave way, so its edits are in none.
    pub(crate) fn copy_again() {
        crate::luau::NEEDS_COPY.store(true, Relaxed);
        let now = clock_ms();
        let before = UNCOPIED_BEFORE.load(Relaxed);
        UNCOPIED.store(if before == 0 { now } else { before }, Relaxed);
        let mut timers = TIMERS.lock().unwrap_or_else(|e| e.into_inner());
        let own = |t: &&mut Timer| t.own && t.elapse == super::RECOVERY_MS;
        if let Some(t) = timers.iter_mut().find(own) {
            t.due = now + AUTOSAVE_MS;
        }
        drop(timers);
        // SAFETY: our own event. The main thread may already wait for a later time.
        unsafe { SetEvent(loop_event()) };
    }

    static SET_TIMER: AtomicUsize = AtomicUsize::new(0);
    static KILL_TIMER: AtomicUsize = AtomicUsize::new(0);
    static MSG_WAIT: AtomicUsize = AtomicUsize::new(0);
    static PEEK_MESSAGE: AtomicUsize = AtomicUsize::new(0);
    static POST_MESSAGE: AtomicUsize = AtomicUsize::new(0);
    static WSA_WAIT: AtomicUsize = AtomicUsize::new(0);
    static SELECT: AtomicUsize = AtomicUsize::new(0);
    static WSA_EVENTS: AtomicUsize = AtomicUsize::new(0);
    static WAIT_ON_ADDR: AtomicUsize = AtomicUsize::new(0);
    static SLEEP: AtomicUsize = AtomicUsize::new(0);
    static WAIT_SINGLE: AtomicUsize = AtomicUsize::new(0);

    fn clock_ms() -> u64 {
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed().as_millis() as u64
    }

    fn current_tid() -> u32 {
        unsafe { GetCurrentThreadId() }
    }

    fn wake_event() -> HANDLE {
        *WAKE_EVENT.get_or_init(|| unsafe {
            CreateEventW(std::ptr::null(), 1, 1, std::ptr::null()) as usize
        }) as HANDLE
    }

    fn wake_by_address_all(addr: *const c_void) {
        static FN: OnceLock<Option<unsafe extern "system" fn(*const c_void)>> = OnceLock::new();
        let f = *FN.get_or_init(|| {
            for dll in ["api-ms-win-core-synch-l1-2-0.dll", "kernelbase.dll"] {
                let wide: Vec<u16> = dll.encode_utf16().chain([0]).collect();
                let m = unsafe { GetModuleHandleW(wide.as_ptr()) };
                if !m.is_null()
                    && let Some(p) = unsafe { GetProcAddress(m, c"WakeByAddressAll".as_ptr() as _) }
                {
                    return Some(unsafe {
                        std::mem::transmute::<
                            unsafe extern "system" fn() -> isize,
                            unsafe extern "system" fn(*const c_void),
                        >(p)
                    });
                }
            }
            None
        });
        if let Some(f) = f {
            unsafe { f(addr) };
        }
    }

    fn wake_parked_sync() {
        for slot in &PARKED_ADDRS {
            let addr = slot.load(Acquire);
            if addr != 0 {
                wake_by_address_all(addr as *const c_void);
            }
        }
    }

    pub(super) fn note_main_thread() {
        let _ = MAIN_TID.compare_exchange(0, current_tid(), Relaxed, Relaxed);
    }

    pub(super) fn note_present() {
        note_main_thread();
        LAST_PRESENT_MS.store(clock_ms(), Relaxed);
        if !DEEP_PARKED.load(Relaxed) && SYNC_PARKED.load(Relaxed) != 0 {
            wake_parked_sync();
        }
    }

    fn waker() -> &'static std::thread::Thread {
        static WAKER: OnceLock<std::thread::Thread> = OnceLock::new();
        let watch = || {
            loop {
                while !DEEP_PARKED.load(SeqCst) && SYNC_PARKED.load(SeqCst) != 0 {
                    wake_parked_sync();
                    std::thread::sleep(Duration::from_millis(5));
                }
                WATCHED.store(false, SeqCst);
                let away = AWAY.load(SeqCst);
                if away == 0 || !DEEP_PARKED.load(SeqCst) {
                    std::thread::park();
                    continue;
                }
                WATCHED.store(true, SeqCst);
                match (away + AWAY_MS).saturating_sub(clock_ms()) {
                    0 => unpark(),
                    left => std::thread::park_timeout(Duration::from_millis(left)),
                }
            }
        };
        WAKER.get_or_init(|| std::thread::spawn(watch).thread().clone())
    }

    /// The main thread goes to work and leaves the others parked. If it needs one that sleeps until
    /// the end of the park, it would wait for good: the park ends when it does not come back soon.
    fn main_leaves() {
        AWAY.store(clock_ms().max(1), SeqCst);
        if !WATCHED.swap(true, SeqCst) {
            waker().unpark();
        }
    }

    pub(super) fn unpark() {
        let parked = DEEP_PARKED.swap(false, SeqCst);
        if let Some(&h) = WAKE_EVENT.get() {
            unsafe { SetEvent(h as HANDLE) };
        }
        if SYNC_PARKED.load(SeqCst) != 0 {
            wake_parked_sync();
            waker().unpark();
        }
        if parked {
            crate::qt::pause_fast_timers(false);
        }
    }

    pub(super) fn shutting_down() -> bool {
        SHUTTING_DOWN.load(Acquire)
    }

    pub(super) fn begin_shutdown() {
        SHUTTING_DOWN.store(true, SeqCst);
        unpark();
    }

    pub(super) fn unpark_for(ms: u64) {
        ACTIVE_UNTIL_MS.fetch_max(clock_ms() + ms, Release);
        unpark();
    }

    /// What each thread waits on without a handle, 0 while it runs.
    static SLEEPERS: Mutex<Vec<Arc<AtomicUsize>>> = Mutex::new(Vec::new());

    thread_local! {
        static SEEN_COLLECT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        static SLEEPER: Arc<AtomicUsize> = {
            let own = Arc::<AtomicUsize>::default();
            SLEEPERS.lock().unwrap().push(own.clone());
            own
        };
    }

    /// The event that ends with this generation: one for the even, one for the odd.
    fn collect_event(generation: u64) -> HANDLE {
        static EVENTS: OnceLock<[usize; 2]> = OnceLock::new();
        let events = EVENTS.get_or_init(|| {
            // SAFETY: two events without a name.
            [(); 2].map(|()| unsafe {
                CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) as usize
            })
        });
        events[generation as usize & 1] as HANDLE
    }

    /// Every thread gives its free memory back, which only the thread itself can: before its next
    /// wait, or now if it sleeps already. Else a thread that sleeps through the end of a test keeps
    /// all that the test needed.
    pub(super) fn bump_collect() {
        let mut sleepers = SLEEPERS.lock().unwrap();
        let generation = COLLECT_GEN.load(Acquire);
        // SAFETY: our own events; an address is only looked up among those waited on.
        unsafe {
            ResetEvent(collect_event(generation + 1));
            COLLECT_GEN.store(generation + 1, SeqCst);
            SetEvent(collect_event(generation));
        }
        sleepers.retain(|sleeper| {
            let address = sleeper.load(SeqCst);
            if address != 0 {
                wake_by_address_all(address as *const c_void);
            }
            Arc::strong_count(sleeper) > 1
        });
    }

    /// Give this thread's free memory back if that was asked for since the last time, and return
    /// the event that asks for it next.
    fn collect_thread_heap() -> HANDLE {
        let generation = COLLECT_GEN.load(SeqCst);
        if SEEN_COLLECT.replace(generation) != generation {
            crate::holes::collect();
        }
        collect_event(generation)
    }

    /// An interruption to collect memory counts against the original timeout.
    fn time_left(timeout: u32) -> impl Fn() -> u32 {
        let start = (timeout != INFINITE).then(Instant::now);
        move || match start {
            None => INFINITE,
            Some(start) => u128::from(timeout).saturating_sub(start.elapsed().as_millis()) as u32,
        }
    }

    /// Wait for one of `handles`, and give free memory back whenever that is asked for.
    unsafe fn wait_any(handles: &[HANDLE], timeout: u32, alertable: i32) -> u32 {
        let n = handles.len();
        let left = time_left(timeout);
        loop {
            let mut all = [collect_thread_heap(); 64];
            all[..n].copy_from_slice(handles);
            let r = unsafe {
                WaitForMultipleObjectsEx(n as u32 + 1, all.as_ptr(), 0, left(), alertable)
            };
            if r != WAIT_OBJECT_0 + n as u32 {
                return r;
            }
        }
    }

    pub(super) fn on_ipc(msg: &Message<'_>) {
        // The driver sends the first two by itself. A test waits for a copy of the last edits anyway.
        if !matches!(
            msg,
            Message::KeepStepping(_)
                | Message::QueryInstanceCount
                | Message::PreparePlay(_)
                | Message::StartPlay(_)
        ) {
            worked();
        }
        match msg {
            Message::Shutdown => begin_shutdown(),
            Message::CloseDocument { .. } => unpark_for(10_000),
            Message::SaveDocument { .. } => unpark_for(500),
            Message::StartPlay(_) | Message::PreparePlay(1..) => unpark_for(3000),
            Message::StopPlay => unpark_for(6000),
            Message::OpenDocument { .. } | Message::OpenCloudPlace { .. } => unpark_for(2000),
            Message::PluginInput { .. } if crate::luau::play_active() => {}
            Message::RequestFrame {
                width: 0,
                height: 0,
                ..
            } => {}
            Message::RequestFrame { .. }
            | Message::RequestPluginFrame { .. }
            | Message::PluginInput { .. } => unpark_for(PARK_QUIET_MS),
            Message::ActivatePluginCommand { .. }
            | Message::SetPluginWidgetOpen { .. }
            | Message::ChoosePluginMenuItem { .. } => unpark_for(super::SETTLE_MS + 50),
            // Studio's action states settle over the engine steps after a selection change;
            // the open context menu follows them like Explorer's BindToChangedAsync. An
            // action runs on the steps after its activation, as in Studio's running engine.
            Message::QueryExplorerMenu { watch: true, .. } | Message::InvokeExplorerAction(_) => {
                frame::hold(super::SETTLE_MS);
                unpark_for(super::SETTLE_MS + 50);
            }
            _ => unpark_for(300),
        }
    }

    fn remaining_ms(now: u64, active_until: u64, last_present: u64) -> u32 {
        let active_rem = active_until.saturating_sub(now);
        let present_rem = last_present
            .saturating_add(PARK_QUIET_MS)
            .saturating_sub(now);
        active_rem.max(present_rem).min(u32::MAX as u64) as u32
    }

    fn can_eventually_park() -> bool {
        Speed::ThreadPark.on()
            && !SHUTTING_DOWN.load(Acquire)
            && !frame::has_pending()
            && !frame::play_closing()
            // Headless shows no picture.
            && (crate::headless::on()
                || LAST_PRESENT_MS.load(Relaxed) != 0
                    && frame::window(&Target::Viewport).is_some())
            && !crate::luau::busy()
            && !crate::worker::saving()
    }

    fn park_remaining_ms() -> u32 {
        remaining_ms(
            clock_ms(),
            ACTIVE_UNTIL_MS.load(Acquire),
            LAST_PRESENT_MS.load(Relaxed),
        )
    }

    fn should_deep_park() -> bool {
        can_eventually_park() && park_remaining_ms() == 0
    }

    // Qt and the engine give the main thread work by window messages, Qt sets and kills a timer for
    // each of its wake-ups, and its loop asks for messages some four times per turn. All programs
    // of a Windows session, and all of a Wine, stand in one line for each of these calls. A few
    // dozen headless Studios at work spent most of their main threads' time in that line, and two
    // hundred at once did not get anywhere. So what a Studio tells its own main thread, and that
    // thread's timers, stay in the process, and a Studio at work asks Windows for messages from
    // outside every `ASK_MS`. At rest it waits for them as ever.

    const ASK_MS: u64 = 50;

    /// Messages for the main thread that Windows does not know.
    struct Posted {
        queue: VecDeque<MSG>,
        /// The windows that were posted to, and whether they are the main thread's.
        windows: Vec<(usize, bool)>,
    }
    // SAFETY: a message is plain data.
    unsafe impl Send for Posted {}
    static POSTED: Mutex<Posted> = Mutex::new(Posted {
        queue: VecDeque::new(),
        windows: Vec::new(),
    });
    /// The main thread waits, and `loop_event` ends that.
    static LOOP_WAITS: AtomicBool = AtomicBool::new(false);
    /// Windows may have a message for the main thread, and when it last had none.
    static OUTSIDE: AtomicBool = AtomicBool::new(true);
    static ASKED: AtomicU64 = AtomicU64::new(0);

    fn own_messages() -> bool {
        crate::headless::no_shell()
            && Speed::OwnMessages.on()
            && current_tid() == MAIN_TID.load(Relaxed)
    }

    fn loop_event() -> HANDLE {
        static EVENT: OnceLock<usize> = OnceLock::new();
        // SAFETY: an event without a name that resets itself.
        *EVENT.get_or_init(|| unsafe {
            CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) as usize
        }) as HANDLE
    }

    /// How long Windows need not be asked for messages yet, in ms.
    fn quiet() -> u64 {
        if OUTSIDE.load(Relaxed) {
            return 0;
        }
        (ASKED.load(Relaxed) + ASK_MS).saturating_sub(clock_ms())
    }

    fn asked(found: bool) {
        OUTSIDE.store(found, Relaxed);
        ASKED.store(clock_ms(), Relaxed);
    }

    /// When the next of our own timers is due, in ms.
    fn next_own_timer() -> Option<u32> {
        let now = clock_ms();
        let timers = TIMERS.lock().unwrap_or_else(|e| e.into_inner());
        let due = timers.iter().filter(|t| t.own && !t.paused).map(|t| t.due);
        due.min().map(|due| due.saturating_sub(now) as u32)
    }

    /// The message of the own timer that is due the longest, for `take` until its next time. Like
    /// those of Windows, one that was not looked at for several periods fires once.
    fn due_timer(now: u64, take: bool) -> Option<MSG> {
        let mut timers = TIMERS.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let due = timers.iter().enumerate();
            let due = due.filter(|(_, t)| t.own && !t.paused && t.due <= now);
            let (i, _) = due.min_by_key(|(_, t)| t.due)?;
            let t = &mut timers[i];
            if unsafe { IsWindow(t.hwnd as HWND) } == 0 {
                timers.swap_remove(i);
                continue;
            }
            // Studio refuses overlapping saves and loses access to place metadata
            // while a test closes.
            if t.elapse == super::RECOVERY_MS
                && (crate::worker::saving()
                    || crate::worker::RECOVERING.load(Acquire)
                    || frame::play_closing()
                    || copy_waits(now))
            {
                t.due = now + AUTOSAVE_MS;
                continue;
            }
            if take {
                if t.elapse == super::RECOVERY_MS {
                    COPY_BEGAN.store(if copy_overdue(now) { 0 } else { now.max(1) }, Relaxed);
                    UNCOPIED_BEFORE.store(UNCOPIED.swap(0, Relaxed), Relaxed);
                    let edited = crate::luau::NEEDS_COPY.swap(false, Relaxed);
                    crate::worker::AFTER_EDIT.store(edited, Release);
                }
                let period = u64::from(t.elapse.max(USER_TIMER_MINIMUM));
                t.due += ((now - t.due) / period + 1) * period;
            }
            return Some(MSG {
                hwnd: t.hwnd as HWND,
                message: WM_TIMER,
                wParam: t.id,
                lParam: 0,
                time: unsafe { GetTickCount() },
                pt: POINT { x: 0, y: 0 },
            });
        }
    }

    /// The timers that the main thread has had since before it was known become its own too.
    fn take_over_timers() {
        static DONE: AtomicBool = AtomicBool::new(false);
        if DONE.swap(true, Relaxed) {
            return;
        }
        let kill: unsafe extern "system" fn(HWND, usize) -> i32 =
            unsafe { std::mem::transmute(KILL_TIMER.load(Acquire)) };
        let tid = current_tid();
        let mut timers = TIMERS.lock().unwrap_or_else(|e| e.into_inner());
        for t in timers.iter_mut().filter(|t| t.tid == tid && t.proc == 0) {
            t.own = t.paused || unsafe { kill(t.hwnd as HWND, t.id) } != 0;
        }
    }

    /// Something of our own waits for the main thread's loop.
    fn own_waiting() -> bool {
        !posted().queue.is_empty() || next_own_timer() == Some(0)
    }

    fn posted() -> std::sync::MutexGuard<'static, Posted> {
        POSTED.lock().unwrap_or_else(|e| e.into_inner())
    }

    impl Posted {
        fn is_main_window(&mut self, hwnd: HWND, main: u32) -> bool {
            if let Some((_, ours)) = self.windows.iter().find(|w| w.0 == hwnd as usize) {
                return *ours && unsafe { IsWindow(hwnd) } != 0;
            }
            let ours = unsafe { GetWindowThreadProcessId(hwnd, std::ptr::null_mut()) } == main;
            // Windows of threads come and go.
            if self.windows.len() == 64 {
                self.windows.clear();
            }
            self.windows.push((hwnd as usize, ours));
            ours
        }

        /// The first one that a `PeekMessage` with these arguments finds.
        fn find(&mut self, hwnd: HWND, first: u32, last: u32, take: bool) -> Option<MSG> {
            let i = self.queue.iter().position(|m| {
                (hwnd.is_null() || hwnd == m.hwnd)
                    && (first == 0 && last == 0 || (first..=last).contains(&m.message))
            })?;
            if take {
                self.queue.remove(i)
            } else {
                self.queue.get(i).copied()
            }
        }
    }

    unsafe extern "system" fn post_message(
        hwnd: HWND,
        message: u32,
        wparam: usize,
        lparam: isize,
    ) -> i32 {
        let main = MAIN_TID.load(Relaxed);
        let ours = main != 0
            && message >= WM_USER
            && !hwnd.is_null()
            && crate::headless::no_shell()
            && Speed::OwnMessages.on();
        if ours {
            let mut posted = posted();
            if posted.is_main_window(hwnd, main) {
                posted.queue.push_back(MSG {
                    hwnd,
                    message,
                    wParam: wparam,
                    lParam: lparam,
                    time: unsafe { GetTickCount() },
                    pt: POINT { x: 0, y: 0 },
                });
                drop(posted);
                if LOOP_WAITS.load(SeqCst) {
                    unsafe { SetEvent(loop_event()) };
                }
                return 1;
            }
        }
        let genuine: unsafe extern "system" fn(HWND, u32, usize, isize) -> i32 =
            unsafe { std::mem::transmute(POST_MESSAGE.load(Acquire)) };
        unsafe { genuine(hwnd, message, wparam, lparam) }
    }

    unsafe extern "system" fn peek_message(
        message: *mut MSG,
        hwnd: HWND,
        first: u32,
        last: u32,
        remove: u32,
    ) -> i32 {
        let genuine: unsafe extern "system" fn(*mut MSG, HWND, u32, u32, u32) -> i32 =
            unsafe { std::mem::transmute(PEEK_MESSAGE.load(Acquire)) };
        if !own_messages() || remove > PM_REMOVE {
            return unsafe { genuine(message, hwnd, first, last, remove) };
        }
        take_over_timers();
        let take = remove == PM_REMOVE;
        let all = hwnd.is_null() && first == 0 && last == 0;
        if all && quiet() == 0 {
            let found = unsafe { genuine(message, hwnd, first, last, remove) };
            asked(found != 0);
            if found != 0 {
                return found;
            }
        }
        let found = posted().find(hwnd, first, last, take);
        let Some(found) = found.or_else(|| all.then(|| due_timer(clock_ms(), take)).flatten())
        else {
            return if all {
                0
            } else {
                unsafe { genuine(message, hwnd, first, last, remove) }
            };
        };
        unsafe { *message = found };
        1
    }

    /// `MsgWaitForMultipleObjectsEx` for a main thread whose own messages Windows does not know.
    /// `genuine` asks Windows, for one handle more.
    fn own_wait(
        handles: &[HANDLE],
        timeout: u32,
        flags: u32,
        genuine: impl Fn(u32, *const HANDLE, u32) -> u32,
    ) -> u32 {
        let n = handles.len() as u32;
        let mut all = [loop_event(); 64];
        all[..handles.len()].copy_from_slice(handles);
        let left = time_left(timeout);
        LOOP_WAITS.store(true, SeqCst);
        let ended = loop {
            if own_waiting() {
                break WAIT_OBJECT_0 + n;
            }
            let limit = left().min(next_own_timer().unwrap_or(INFINITE));
            // At rest the wait has to end for a message at once, and to be the only one.
            let quiet = if DEEP_PARKED.load(Acquire) {
                0
            } else {
                quiet()
            };
            let r = if quiet > 0 {
                let limit = limit.min(quiet as u32);
                let alertable = i32::from(flags & MWMO_ALERTABLE != 0);
                unsafe { WaitForMultipleObjectsEx(n + 1, all.as_ptr(), 0, limit, alertable) }
            } else {
                let r = genuine(n + 1, all.as_ptr(), limit);
                asked(r == WAIT_OBJECT_0 + n + 1);
                r
            };
            if r == WAIT_OBJECT_0 + n + 1 {
                break r - 1;
            }
            if r != WAIT_OBJECT_0 + n && (r != WAIT_TIMEOUT || left() == 0) {
                break r;
            }
        };
        LOOP_WAITS.store(false, SeqCst);
        ended
    }

    fn set_thread_timers(tid: u32, pause: bool) {
        let addr = if pause {
            KILL_TIMER.load(Relaxed)
        } else {
            SET_TIMER.load(Relaxed)
        };
        if addr == 0 {
            return;
        }
        let now = clock_ms();
        TIMERS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain_mut(|t| {
                if t.tid == tid && t.paused != pause {
                    let period = u64::from(t.elapse);
                    if unsafe { IsWindow(t.hwnd as HWND) } == 0 {
                        return false;
                    }
                    if t.own {
                        t.paused = pause;
                        if !pause && period < LONG_TIMER_MS {
                            t.due = now + period;
                        }
                    } else if pause {
                        let kill: unsafe extern "system" fn(HWND, usize) -> i32 =
                            unsafe { std::mem::transmute(addr) };
                        if unsafe { kill(t.hwnd as HWND, t.id) } != 0 {
                            t.paused = true;
                            if now >= t.started + period {
                                // It fired by itself.
                                t.due = now + period;
                            }
                        }
                    } else {
                        let set: unsafe extern "system" fn(HWND, usize, u32, usize) -> usize =
                            unsafe { std::mem::transmute(addr) };
                        unsafe { set(t.hwnd as HWND, t.id, t.elapse, t.proc) };
                        t.paused = false;
                        t.started = now;
                        if period >= LONG_TIMER_MS && now >= t.due {
                            t.due = now + period;
                            unsafe {
                                PostMessageW(t.hwnd as HWND, WM_TIMER, t.id, t.proc as isize)
                            };
                        }
                    }
                }
                true
            });
    }

    /// How long the parked main thread may wait. A place with unsaved changes needs its autosave,
    /// also when nobody touches it.
    fn park_limit(tid: u32) -> u32 {
        if !crate::luau::dirty() {
            return INFINITE;
        }
        let now = clock_ms();
        let timers = TIMERS.lock().unwrap_or_else(|e| e.into_inner());
        timers
            .iter()
            .filter(|t| t.tid == tid && u64::from(t.elapse) >= LONG_TIMER_MS)
            .map(|t| t.due.saturating_sub(now) as u32)
            .min()
            .unwrap_or(INFINITE)
    }

    fn enter_deep_park(tid: u32) -> bool {
        unsafe { ResetEvent(wake_event()) };
        DEEP_PARKED.store(true, SeqCst);
        if !should_deep_park() {
            unpark();
            return false;
        }
        crate::qt::pause_fast_timers(true);
        set_thread_timers(tid, true);
        if !DEEP_PARKED.load(Acquire) {
            crate::qt::pause_fast_timers(false);
            set_thread_timers(tid, false);
            return false;
        }
        true
    }

    fn resolve_export(dll: &str, sym: &str) -> Option<usize> {
        let cdll = format!("{dll}\0");
        let csym = format!("{sym}\0");
        let m = unsafe { GetModuleHandleA(cdll.as_ptr()) };
        if m.is_null() {
            return None;
        }
        unsafe { GetProcAddress(m, csym.as_ptr()) }.map(|p| p as usize)
    }

    pub(super) unsafe fn consider(module: *const u8, path: &str) {
        let lower = path.to_ascii_lowercase();
        let is_exe = crate::is_host_path(path);
        let h = |dll: &str, sym: &str, f: usize, orig: &AtomicUsize| {
            let Some(resolved) = resolve_export(dll, sym) else {
                return;
            };
            orig.store(resolved, Release);
            if let Ok(Redirect::Done(g)) = unsafe { redirect(module, dll, sym, f) } {
                orig.store(g, Release);
                line(format_args!("park: redirect {dll}!{sym} in {path}"));
            }
        };
        if is_exe || lower.ends_with("\\qt5core.dll") {
            h(
                "user32.dll",
                "SetTimer",
                set_timer as *const () as usize,
                &SET_TIMER,
            );
            h(
                "user32.dll",
                "KillTimer",
                kill_timer as *const () as usize,
                &KILL_TIMER,
            );
            h(
                "user32.dll",
                "MsgWaitForMultipleObjectsEx",
                msg_wait as *const () as usize,
                &MSG_WAIT,
            );
            if crate::headless::no_shell() && Speed::Trim.on() {
                let (name, replacement) = if is_exe {
                    ("CreateThreadpoolWait", pool_wait as *const () as usize)
                } else {
                    ("WaitForMultipleObjects", qt_wait as *const () as usize)
                };
                let _ = unsafe { redirect(module, "kernel32.dll", name, replacement) };
            }
            h(
                "user32.dll",
                "PeekMessageW",
                peek_message as *const () as usize,
                &PEEK_MESSAGE,
            );
            h(
                "user32.dll",
                "PostMessageW",
                post_message as *const () as usize,
                &POST_MESSAGE,
            );
        }
        if is_exe {
            if crate::headless::no_shell() {
                h(
                    "ws2_32.dll",
                    "select",
                    select as *const () as usize,
                    &SELECT,
                );
                sockets::install(|symbol, ours, genuine| h("ws2_32.dll", symbol, ours, genuine));
            }
            h(
                "ws2_32.dll",
                "WSAWaitForMultipleEvents",
                wsa_wait as *const () as usize,
                &WSA_WAIT,
            );
            h(
                "ws2_32.dll",
                "WSAEnumNetworkEvents",
                wsa_events as *const () as usize,
                &WSA_EVENTS,
            );
            h(
                "api-ms-win-core-synch-l1-2-0.dll",
                "WaitOnAddress",
                wait_on_address as *const () as usize,
                &WAIT_ON_ADDR,
            );
            h(
                "kernel32.dll",
                "Sleep",
                sleep_hook as *const () as usize,
                &SLEEP,
            );
            h(
                "kernel32.dll",
                "WaitForSingleObject",
                wait_single_hook as *const () as usize,
                &WAIT_SINGLE,
            );
        }
    }

    // Qt's watcher of adopted threads sleeps here between exits. Include the
    // same collection event as for Studio's workers when there is room.
    unsafe extern "system" fn qt_wait(
        count: u32,
        handles: *const HANDLE,
        all: i32,
        timeout: u32,
    ) -> u32 {
        if all != 0 || timeout == 0 || !(1..64).contains(&count) {
            return unsafe { WaitForMultipleObjects(count, handles, all, timeout) };
        }
        // SAFETY: Qt keeps all count handles valid for the duration of this wait.
        let handles = unsafe { std::slice::from_raw_parts(handles, count as usize) };
        unsafe { wait_any(handles, timeout, 0) }
    }

    // Studio's child-exit callback can land on a different pool thread each time.
    // Even its two small allocations can claim a whole abandoned allocator segment.
    type WaitCallback =
        unsafe extern "system" fn(PTP_CALLBACK_INSTANCE, *mut c_void, PTP_WAIT, u32);

    unsafe extern "system" fn pool_wait(
        callback: WaitCallback,
        context: *mut c_void,
        environment: *const TP_CALLBACK_ENVIRON_V3,
    ) -> PTP_WAIT {
        static EXIT: OnceLock<WaitCallback> = OnceLock::new();
        unsafe extern "system" fn child_exit(
            instance: PTP_CALLBACK_INSTANCE,
            context: *mut c_void,
            wait: PTP_WAIT,
            result: u32,
        ) {
            // SAFETY: registered only after storing the original, with its own context.
            unsafe { EXIT.get().unwrap()(instance, context, wait, result) };
            crate::holes::collect();
        }
        // The executable has one callback. Pass any other caller through intact.
        let callback = if std::ptr::fn_addr_eq(callback, *EXIT.get_or_init(|| callback)) {
            child_exit
        } else {
            callback
        };
        unsafe { CreateThreadpoolWait(Some(callback), context, environment) }
    }

    unsafe extern "system" fn set_timer(hwnd: HWND, id: usize, elapse: u32, proc: usize) -> usize {
        let genuine: unsafe extern "system" fn(HWND, usize, u32, usize) -> usize =
            unsafe { std::mem::transmute(SET_TIMER.load(Acquire)) };
        if hwnd.is_null() {
            return unsafe { genuine(hwnd, id, elapse, proc) };
        }
        let tid = current_tid();
        // Windows calls a `proc` only for its own timers.
        let own = id != 0 && proc == 0 && own_messages();
        let (ret, paused) = if own {
            (id, DEEP_PARKED.load(Acquire))
        } else if DEEP_PARKED.load(Acquire) && id != 0 {
            (id, true)
        } else {
            let ret = unsafe { genuine(hwnd, id, elapse, proc) };
            let paused = ret != 0
                && DEEP_PARKED.load(Acquire)
                && KILL_TIMER.load(Relaxed) != 0
                && unsafe {
                    let kill: unsafe extern "system" fn(HWND, usize) -> i32 =
                        std::mem::transmute(KILL_TIMER.load(Relaxed));
                    kill(hwnd, ret) != 0
                };
            (ret, paused)
        };
        if ret != 0 {
            let now = clock_ms();
            let mut list = TIMERS.lock().unwrap_or_else(|e| e.into_inner());
            let entry = Timer {
                tid,
                hwnd: hwnd as usize,
                id: ret,
                elapse,
                proc,
                paused,
                own,
                started: now,
                due: first_due(now, elapse, own),
            };
            if let Some(t) = list
                .iter_mut()
                .find(|t| t.hwnd == entry.hwnd && t.id == entry.id)
            {
                *t = entry;
            } else {
                list.push(entry);
            }
        }
        ret
    }

    unsafe extern "system" fn kill_timer(hwnd: HWND, id: usize) -> i32 {
        let genuine: unsafe extern "system" fn(HWND, usize) -> i32 =
            unsafe { std::mem::transmute(KILL_TIMER.load(Acquire)) };
        if !hwnd.is_null() && id != 0 {
            let mut list = TIMERS.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(i) = list
                .iter()
                .position(|t| t.hwnd == hwnd as usize && t.id == id)
            {
                let t = list.swap_remove(i);
                if t.paused || t.own {
                    return 1;
                }
            }
        }
        unsafe { genuine(hwnd, id) }
    }

    unsafe extern "system" fn msg_wait(
        count: u32,
        handles: *const HANDLE,
        timeout: u32,
        mask: u32,
        flags: u32,
    ) -> u32 {
        let genuine: unsafe extern "system" fn(u32, *const HANDLE, u32, u32, u32) -> u32 =
            unsafe { std::mem::transmute(MSG_WAIT.load(Acquire)) };
        let own = own_messages() && flags & 1 == 0 && count < 61;
        if own && timeout == 0 && quiet() > 0 {
            let mut all = [loop_event(); 64];
            if count > 0 {
                let handles = unsafe { std::slice::from_raw_parts(handles, count as usize) };
                all[..count as usize].copy_from_slice(handles);
            }
            if own_waiting() {
                return WAIT_OBJECT_0 + count;
            }
            let alertable = i32::from(flags & MWMO_ALERTABLE != 0);
            return match unsafe {
                WaitForMultipleObjectsEx(count + 1, all.as_ptr(), 0, 0, alertable)
            } {
                // Of an earlier wake-up.
                r if r == WAIT_OBJECT_0 + count => WAIT_TIMEOUT,
                r => r,
            };
        }
        if timeout == 0 || flags & 1 != 0 || count >= 61 {
            let r = unsafe { genuine(count, handles, timeout, mask, flags) };
            if own && r == WAIT_OBJECT_0 + count {
                OUTSIDE.store(true, Relaxed);
            }
            return if own && r == WAIT_TIMEOUT && own_waiting() {
                WAIT_OBJECT_0 + count
            } else {
                r
            };
        }
        // Wine goes on reporting a repaint of a hidden window that no `PeekMessage` hands out, and a
        // wait that ends for input already in the queue would never rest.
        let outside = |count, handles, timeout, mask| unsafe {
            let empty = PeekMessageW(&mut std::mem::zeroed(), std::ptr::null_mut(), 0, 0, 0) == 0;
            let seen = if empty { MWMO_INPUTAVAILABLE } else { 0 };
            genuine(count, handles, timeout, mask, flags & !seen)
        };
        let wait = |count: u32, handles: *const HANDLE, timeout, mask| {
            if !own {
                return outside(count, handles, timeout, mask);
            }
            let handles = match count {
                0 => &[],
                n => unsafe { std::slice::from_raw_parts(handles, n as usize) },
            };
            own_wait(handles, timeout, flags, |n, all, limit| {
                outside(n, all, limit, mask)
            })
        };
        let tid = current_tid();
        let is_main = tid == MAIN_TID.load(Relaxed);
        let mut buf = [std::ptr::null_mut(); 64];
        if count > 0 && !handles.is_null() {
            let slice = unsafe { std::slice::from_raw_parts(handles, count as usize) };
            buf[..count as usize].copy_from_slice(slice);
        }
        // The same for the first `n` of `buf`, but a step for listeners alone that is due meanwhile
        // is taken, and None then.
        let beating = |buf: &mut [HANDLE; 64], n: u32, limit: u32, mask| {
            let wait = |n, handles, limit, mask| {
                AWAY.store(0, SeqCst);
                let r = wait(n, handles, limit, mask);
                if DEEP_PARKED.load(SeqCst) {
                    main_leaves();
                }
                r
            };
            match beat::next() {
                None => return Some(wait(n, buf.as_ptr(), limit, mask)),
                Some(beat::Next::In(ms)) => {
                    let r = wait(n, buf.as_ptr(), limit.min(ms), mask);
                    if r != WAIT_TIMEOUT || ms > limit {
                        return Some(r);
                    }
                }
                Some(beat::Next::Timer(timer)) => {
                    buf[n as usize] = timer;
                    let r = wait(n + 1, buf.as_ptr(), limit, mask);
                    if r != WAIT_OBJECT_0 + n {
                        // One more is a message.
                        return Some(if r == WAIT_OBJECT_0 + n + 1 { r - 1 } else { r });
                    }
                }
            }
            beat::step();
            None
        };
        loop {
            if is_main && !DEEP_PARKED.load(Acquire) && can_eventually_park() {
                let rem = park_remaining_ms();
                if rem != 0 {
                    // Another thread may have ended the park while this one was at work.
                    set_thread_timers(tid, false);
                }
                if rem == 0 {
                    enter_deep_park(tid);
                } else if timeout == INFINITE {
                    match beating(&mut buf, count, rem, mask) {
                        None | Some(WAIT_TIMEOUT) => continue,
                        Some(r) => return r,
                    }
                } else if timeout > rem {
                    let r = wait(count, handles, rem, mask);
                    if r == WAIT_TIMEOUT {
                        continue;
                    }
                    return r;
                }
            }
            if DEEP_PARKED.load(Acquire) {
                set_thread_timers(tid, true);
                buf[count as usize] = wake_event();
                let r = if is_main {
                    let limit = park_limit(tid);
                    let Some(r) = beating(&mut buf, count + 1, limit, mask & !QS_TIMER) else {
                        continue;
                    };
                    r
                } else {
                    wait(count + 1, buf.as_ptr(), INFINITE, mask & !QS_TIMER)
                };
                if r == WAIT_TIMEOUT {
                    unpark_for(AUTOSAVE_MS);
                }
                // An event that stays set would end every wait of this park.
                let over = r == WAIT_OBJECT_0 + count;
                if !DEEP_PARKED.load(Acquire) || is_main && (over || !should_deep_park()) {
                    unpark();
                    set_thread_timers(tid, false);
                }
                return if r == WAIT_TIMEOUT
                    || r == WAIT_OBJECT_0 + count
                    || r == WAIT_OBJECT_0 + count + 1
                {
                    WAIT_OBJECT_0 + count
                } else {
                    r
                };
            }
            if SYNC_PARKED.load(Relaxed) != 0 {
                wake_parked_sync();
            }
            set_thread_timers(tid, false);
            return wait(count, handles, timeout, mask);
        }
    }

    unsafe extern "system" fn select(
        n: i32,
        read: *mut FD_SET,
        write: *mut FD_SET,
        except: *mut FD_SET,
        timeout: *const TIMEVAL,
    ) -> i32 {
        // The socket workers wait here between tests. Let them share their pages too.
        collect_thread_heap();
        // SAFETY: exactly the sets and timeout supplied to Winsock by the caller.
        unsafe {
            let genuine: sockets::Select = std::mem::transmute(SELECT.load(Acquire));
            sockets::select(read, write, except, timeout, genuine, |events, timeout| {
                wait_any(events, timeout, 0)
            })
            .unwrap_or_else(|| genuine(n, read, write, except, timeout))
        }
    }

    unsafe extern "system" fn wsa_wait(
        count: u32,
        events: *const HANDLE,
        wait_all: i32,
        timeout: u32,
        alertable: i32,
    ) -> u32 {
        let genuine: unsafe extern "system" fn(u32, *const HANDLE, i32, u32, i32) -> u32 =
            unsafe { std::mem::transmute(WSA_WAIT.load(Acquire)) };
        let n = count as usize;
        // A wait takes 64, of which two are ours, and ends with the first.
        if current_tid() == MAIN_TID.load(Relaxed)
            || !(1..=62).contains(&n)
            || wait_all != 0 && n > 1
        {
            return unsafe { genuine(count, events, wait_all, timeout, alertable) };
        }
        // Less only while a request is under way: until its next timer, or see net.rs `web_wait`.
        let short = timeout < 1000;
        let mut handles = [wake_event(); 63];
        // SAFETY: the caller's handles.
        handles[..n].copy_from_slice(unsafe { std::slice::from_raw_parts(events, n) });
        if !DEEP_PARKED.load(Acquire) {
            let r = unsafe { wait_any(&handles[..n], timeout, alertable) };
            if r != WAIT_TIMEOUT || short || !DEEP_PARKED.load(Acquire) {
                return r;
            }
        }
        let limit = if short { timeout } else { INFINITE };
        let r = unsafe { wait_any(&handles[..n + 1], limit, alertable) };
        if r != count {
            return r;
        }
        unsafe { wait_any(&handles[..n], timeout, alertable) }
    }

    /// What came on which connection, behind the wait.
    unsafe extern "system" fn wsa_events(socket: usize, event: HANDLE, events: *mut i32) -> i32 {
        let socket = sockets::active(socket);
        let genuine: unsafe extern "system" fn(usize, HANDLE, *mut i32) -> i32 =
            unsafe { std::mem::transmute(WSA_EVENTS.load(Acquire)) };
        let r = unsafe { genuine(socket, event, events) };
        // SAFETY: the bits of the events come first.
        if r == 0 && unsafe { *events } != 0 {
            // SAFETY: the caller's open socket, which stays its own.
            let stream = ManuallyDrop::new(unsafe { TcpStream::from_raw_socket(socket as u64) });
            let to = stream.peer_addr();
            frame::web_answer(to.is_ok_and(|to| to.ip().to_canonical().is_loopback()));
        }
        r
    }

    fn alloc_slot(table: &[AtomicUsize], addr: usize) -> Option<usize> {
        table
            .iter()
            .position(|slot| slot.compare_exchange(0, addr, AcqRel, Relaxed).is_ok())
    }

    unsafe extern "system" fn wait_on_address(
        address: *const c_void,
        compare: *const c_void,
        size: usize,
        timeout: u32,
    ) -> i32 {
        let genuine: unsafe extern "system" fn(*const c_void, *const c_void, usize, u32) -> i32 =
            unsafe { std::mem::transmute(WAIT_ON_ADDR.load(Acquire)) };
        if timeout == 0 || SHUTTING_DOWN.load(Acquire) || current_tid() == MAIN_TID.load(Relaxed) {
            return unsafe { genuine(address, compare, size, timeout) };
        }
        // `bump_collect` ends the wait, and the engine must not see that: its threads take every end
        // for a signal, which counts up what they wait on. A thread on its way out has no `SLEEPER`
        // any more.
        let wait = |timeout| {
            let left = time_left(timeout);
            let _ = SLEEPER.try_with(|s| s.store(address as usize, SeqCst));
            let ok = loop {
                collect_thread_heap();
                let ok = unsafe { genuine(address, compare, size, left()) };
                // SAFETY: what is waited on, 4 bytes, stays as long as somebody waits.
                let same = || unsafe {
                    (*address.cast::<AtomicU32>()).load(Acquire) == *compare.cast::<u32>()
                };
                if ok == 0 || SEEN_COLLECT.get() == COLLECT_GEN.load(SeqCst) || !same() {
                    break ok;
                }
            };
            let _ = SLEEPER.try_with(|s| s.store(0, Release));
            ok
        };
        if timeout == INFINITE {
            return wait(INFINITE);
        }
        let left = time_left(timeout);
        let mut timed_out = false;
        if !DEEP_PARKED.load(Acquire) {
            let ok = wait(timeout);
            if ok != 0 || unsafe { GetLastError() } != ERROR_TIMEOUT || !DEEP_PARKED.load(Acquire) {
                return ok;
            }
            timed_out = true;
        }
        let Some(slot_idx) = alloc_slot(&PARKED_ADDRS, address as usize) else {
            return wait(timeout);
        };
        SYNC_PARKED.fetch_add(1, SeqCst);
        if !DEEP_PARKED.load(SeqCst) {
            PARKED_ADDRS[slot_idx].store(0, Release);
            SYNC_PARKED.fetch_sub(1, SeqCst);
            return if timed_out {
                unsafe { SetLastError(ERROR_TIMEOUT) };
                0
            } else {
                unsafe { genuine(address, compare, size, timeout) }
            };
        }
        let ok = wait(INFINITE);
        PARKED_ADDRS[slot_idx].store(0, Release);
        SYNC_PARKED.fetch_sub(1, SeqCst);
        if ok == 0 {
            return ok;
        }
        // The end of the park is not that of the wait. What has changed ends it at once.
        wait(if timed_out { 0 } else { left() })
    }

    unsafe extern "system" fn sleep_hook(ms: u32) {
        let genuine: unsafe extern "system" fn(u32) =
            unsafe { std::mem::transmute(SLEEP.load(Acquire)) };
        if ms > 0 && current_tid() != MAIN_TID.load(Relaxed) {
            let left = time_left(ms);
            let slept = !DEEP_PARKED.load(Acquire);
            if slept {
                collect_thread_heap();
                unsafe { genuine(ms) };
            }
            if DEEP_PARKED.load(Acquire) {
                unsafe { wait_any(&[wake_event()], INFINITE, 0) };
            }
            // The end of the park is not that of the time.
            if !slept && left() > 0 {
                unsafe { genuine(left()) };
            }
            return;
        }
        unsafe { genuine(ms) };
    }

    pub(super) unsafe fn wait_single(genuine_addr: usize, handle: HANDLE, timeout: u32) -> u32 {
        let genuine: unsafe extern "system" fn(HANDLE, u32) -> u32 =
            unsafe { std::mem::transmute(genuine_addr) };
        if timeout == 0
            || handle.is_null()
            || SHUTTING_DOWN.load(Acquire)
            || current_tid() == MAIN_TID.load(Relaxed)
        {
            return unsafe { genuine(handle, timeout) };
        }
        let timeout = crate::sound::pause(handle, timeout);
        let left = time_left(timeout);
        if timeout == INFINITE || !DEEP_PARKED.load(Acquire) {
            let r = match unsafe { wait_any(&[handle], timeout, 0) } {
                // A handle for this thread or process itself counts only alone.
                WAIT_FAILED => unsafe { genuine(handle, timeout) },
                r => r,
            };
            if r != WAIT_TIMEOUT || !DEEP_PARKED.load(Acquire) {
                return r;
            }
        }
        collect_thread_heap();
        if !crate::d3d::park_audio_wait(handle, wake_event()) {
            match unsafe { wait_any(&[handle, wake_event()], INFINITE, 0) } {
                r if r == WAIT_OBJECT_0 + 1 => {}
                WAIT_FAILED => return unsafe { genuine(handle, timeout) },
                r => return r,
            }
        }
        // The end of the park is not that of the wait. A caller that hears so too early may free what
        // the thread it waits for still uses.
        unsafe { wait_any(&[handle], left(), 0) }
    }

    unsafe extern "system" fn wait_single_hook(handle: HANDLE, timeout: u32) -> u32 {
        unsafe { wait_single(WAIT_SINGLE.load(Acquire), handle, timeout) }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn park_quiet_window_waits_for_both_ipc_and_present() {
            assert_eq!(remaining_ms(100, 150, 50), 100);
            assert_eq!(remaining_ms(200, 250, 50), 50);
            assert_eq!(remaining_ms(250, 250, 100), 0);
        }

        #[test]
        fn own_wake_ups_and_timers_end_a_wait() {
            // SAFETY: the desktop's window always exists.
            let hwnd = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetDesktopWindow() };
            let start = clock_ms();
            let timer = |id, due, own| Timer {
                tid: 0,
                hwnd: hwnd as usize,
                id,
                elapse: 40,
                proc: 0,
                paused: false,
                own,
                started: start,
                due,
            };
            *TIMERS.lock().unwrap() = vec![
                timer(1, start, false),
                timer(2, start + 310, true),
                timer(3, start + 300, true),
            ];
            let outside = AtomicUsize::new(0);
            let wait = |timeout| {
                own_wait(&[], timeout, 0, |n, all, limit| unsafe {
                    outside.fetch_add(1, SeqCst);
                    WaitForMultipleObjectsEx(n, all, 0, limit, 0)
                })
            };
            asked(false);
            assert_eq!(wait(5), WAIT_TIMEOUT);
            assert_eq!(wait(INFINITE), WAIT_OBJECT_0);
            assert!((start + 300..start + 5000).contains(&clock_ms()));
            let due = |now, take| due_timer(now, take).map(|m| m.wParam);
            assert_eq!(due(start + 450, false), Some(3));
            assert_eq!(due(start + 450, true), Some(3));
            assert_eq!(due(start + 450, true), Some(2));
            assert_eq!(due(start + 450, true), None);
            assert_eq!(due(start + 460, true), Some(3));
            TIMERS.lock().unwrap().clear();

            // Windows is asked once it was not for a while, and at once when it had something.
            let before = outside.load(SeqCst);
            asked(false);
            assert_eq!(wait(4 * ASK_MS as u32), WAIT_TIMEOUT);
            assert!(outside.load(SeqCst) > before);
            asked(true);
            assert_eq!(quiet(), 0);

            let main = std::thread::spawn(move || {
                own_wait(&[], 10_000, 0, |n, all, limit| unsafe {
                    WaitForMultipleObjectsEx(n, all, 0, limit, 0)
                })
            });
            while !LOOP_WAITS.load(SeqCst) {
                std::thread::yield_now();
            }
            let message = |message| MSG {
                hwnd,
                message,
                ..Default::default()
            };
            posted().queue.extend([1, 2, 3].map(message));
            // SAFETY: our own event.
            unsafe { SetEvent(loop_event()) };
            assert_eq!(main.join().unwrap(), WAIT_OBJECT_0);
            let any = std::ptr::null_mut();
            let take = |hwnd, first, last| {
                let found = posted().find(hwnd, first, last, true);
                found.map(|m| m.message)
            };
            assert_eq!(posted().find(any, 0, 0, false).unwrap().message, 1);
            assert_eq!(take(hwnd, 2, 3), Some(2));
            assert_eq!(take(std::ptr::dangling_mut(), 0, 0), None);
            assert_eq!(take(any, 4, 5), None);
            assert_eq!([(); 3].map(|()| take(any, 0, 0)), [Some(1), Some(3), None]);
        }

        #[test]
        fn parked_addr_slots_allocate_exhaust_and_recycle() {
            let table = [const { AtomicUsize::new(0) }; 2];
            let a = alloc_slot(&table, 0x1000).unwrap();
            let b = alloc_slot(&table, 0x2000).unwrap();
            assert_ne!(a, b);
            assert!(alloc_slot(&table, 0x3000).is_none());
            table[a].store(0, Release);
            assert_eq!(alloc_slot(&table, 0x3000), Some(a));
        }

        #[test]
        fn resolve_export_finds_live_kernel32_symbol_before_iat_redirect() {
            assert!(resolve_export("kernel32.dll", "WaitForSingleObject").is_some());
            assert!(resolve_export("kernel32.dll", "__nonexistent_symbol__").is_none());
        }

        /// One park at a time.
        static ALONE: Mutex<()> = Mutex::new(());

        #[test]
        fn wait_on_address_wakes_when_unpark_races_before_wait() {
            let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
            let wait_fn: unsafe extern "system" fn(
                *const c_void,
                *const c_void,
                usize,
                u32,
            ) -> i32 = {
                let p = resolve_export("api-ms-win-core-synch-l1-2-0.dll", "WaitOnAddress")
                    .or_else(|| resolve_export("kernelbase.dll", "WaitOnAddress"))
                    .expect("WaitOnAddress export");
                unsafe { std::mem::transmute(p) }
            };
            let cell = std::sync::Arc::new(AtomicU32::new(7));
            let addr = std::sync::Arc::as_ptr(&cell) as usize;
            let (done_tx, done_rx) = std::sync::mpsc::channel();
            DEEP_PARKED.store(true, SeqCst);
            let slot_idx = alloc_slot(&PARKED_ADDRS, addr).expect("slot");
            SYNC_PARKED.fetch_add(1, SeqCst);
            assert!(DEEP_PARKED.load(SeqCst));
            // Unpark fires after the waiter checked DEEP_PARKED but before it enters WaitOnAddress.
            unpark();
            let cell_t = cell.clone();
            let handle = std::thread::spawn(move || {
                let cmp = 7u32;
                let ok = unsafe {
                    wait_fn(
                        std::sync::Arc::as_ptr(&cell_t).cast(),
                        (&raw const cmp).cast(),
                        4,
                        INFINITE,
                    )
                };
                PARKED_ADDRS[slot_idx].store(0, Release);
                SYNC_PARKED.fetch_sub(1, SeqCst);
                let _ = done_tx.send(ok);
            });
            let ok = done_rx
                .recv_timeout(Duration::from_millis(500))
                .expect("WaitOnAddress deadlocked after lost unpark wakeup");
            assert_ne!(ok, 0);
            handle.join().unwrap();
            assert_eq!(SYNC_PARKED.load(SeqCst), 0);
        }

        #[test]
        fn the_end_of_a_park_ends_no_wait() {
            let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
            let export = |name| resolve_export("kernelbase.dll", name).unwrap();
            WAIT_ON_ADDR.store(export("WaitOnAddress"), Release);
            SLEEP.store(export("Sleep"), Release);
            WAIT_SINGLE.store(export("WaitForSingleObject"), Release);
            let waits: [(&str, fn()); 3] = [
                ("Sleep", || unsafe { sleep_hook(600) }),
                ("WaitForSingleObject", || unsafe {
                    let event = CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
                    assert_eq!(wait_single_hook(event, 600), WAIT_TIMEOUT);
                }),
                ("WaitOnAddress", || unsafe {
                    let (cell, seven) = (AtomicU32::new(7), 7u32);
                    let ok = wait_on_address(
                        (&raw const cell).cast(),
                        (&raw const seven).cast(),
                        4,
                        600,
                    );
                    assert_eq!((ok, GetLastError()), (0, ERROR_TIMEOUT));
                }),
            ];
            DEEP_PARKED.store(true, SeqCst);
            unsafe { ResetEvent(wake_event()) };
            let all = waits.map(|(name, wait)| {
                let start = Instant::now();
                let thread = std::thread::spawn(move || {
                    wait();
                    start.elapsed()
                });
                (name, thread)
            });
            std::thread::sleep(Duration::from_millis(200));
            unpark();
            let took = all.map(|(name, thread)| (name, thread.join().unwrap()));
            assert!(took.iter().all(|t| t.1.as_millis() >= 595), "{took:?}");
        }

        #[test]
        fn a_park_ends_when_the_main_thread_stays_away() {
            let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
            SLEEP.store(resolve_export("kernelbase.dll", "Sleep").unwrap(), Release);
            DEEP_PARKED.store(true, SeqCst);
            unsafe { ResetEvent(wake_event()) };
            let (done, stopped) = std::sync::mpsc::channel();
            // A thread that looks now and then whether it is to stop.
            std::thread::spawn(move || {
                unsafe { sleep_hook(1) };
                done.send(()).unwrap();
            });
            // While the main thread comes and goes, it sleeps on.
            for _ in 0..20 {
                main_leaves();
                std::thread::sleep(Duration::from_millis(20));
                AWAY.store(0, SeqCst);
            }
            assert!(stopped.try_recv().is_err() && DEEP_PARKED.load(SeqCst));
            main_leaves();
            let r = stopped.recv_timeout(Duration::from_secs(5));
            assert!(
                r.is_ok(),
                "the main thread waits for a sleeping one for good"
            );
        }

        #[test]
        fn a_sleeper_gives_memory_back_and_sleeps_on() {
            let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
            let genuine = resolve_export("kernelbase.dll", "WaitOnAddress").unwrap();
            WAIT_ON_ADDR.store(genuine, Release);
            let cell = Arc::new(AtomicU32::new(7));
            let (done_tx, done_rx) = std::sync::mpsc::channel();
            let own = cell.clone();
            std::thread::spawn(move || {
                let seven = 7u32;
                let ok = unsafe {
                    wait_on_address(
                        Arc::as_ptr(&own).cast(),
                        (&raw const seven).cast(),
                        4,
                        INFINITE,
                    )
                };
                done_tx.send((ok, SEEN_COLLECT.get())).unwrap();
            });
            std::thread::sleep(Duration::from_millis(100));
            bump_collect();
            assert!(done_rx.recv_timeout(Duration::from_millis(200)).is_err());
            cell.store(8, SeqCst);
            wake_by_address_all(Arc::as_ptr(&cell).cast());
            let (ok, seen) = done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_ne!(ok, 0);
            assert_eq!(seen, COLLECT_GEN.load(SeqCst));

            // Repeated collections must not keep restarting a finite wait.
            let timed = std::thread::spawn(|| unsafe {
                assert_eq!(wait_any(&[], 100, 0), WAIT_TIMEOUT);
                let cell = AtomicU32::new(7);
                let seven = 7u32;
                let ok =
                    wait_on_address((&raw const cell).cast(), (&raw const seven).cast(), 4, 100);
                assert_eq!(ok, 0);
                assert_eq!(GetLastError(), ERROR_TIMEOUT);
            });
            for _ in 0..50 {
                std::thread::sleep(Duration::from_millis(20));
                if timed.is_finished() {
                    return timed.join().unwrap();
                }
                bump_collect();
            }
            panic!("collection kept the thread asleep");
        }
    }
}
