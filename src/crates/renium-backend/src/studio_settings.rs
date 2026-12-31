//! Studio Settings: RobloxSettingsDialog's registry walked as its populate and its tree's build
//! walk it, each text translated in the context Studio translates it in. Values go through the
//! standalone session's Luau; the store resets and saves as onReset and closeEvent call it.
use crate::luau::{self, Job, Raw};
use crate::qt;
use renium_ipc::Message;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::Mutex;

mod fonts;

/// The UI spec's RVAs and layouts, derived by renium-prep from the release's own code.
#[derive(Clone, Copy, Deserialize)]
struct Natives {
    registry: u32,
    gate: u32,
    visible: u32,
    read_only: Option<u32>,
    store: [u32; 3],
    context: [u32; 3],
    filter_context: Option<u32>,
    app: [u32; 2],
    defaults: u32,
    /// Header size and vector offset, then a category's.
    groups: [u32; 4],
    /// Entry size, then its name, tooltip, default, has-default, descriptor, restart kind
    /// and visibility kind offsets.
    entry: [u32; 8],
}

fn base() -> usize {
    // SAFETY: the host image, mapped for the process lifetime.
    (unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) })
        as usize
}

fn answer(request: u64, state: &str) {
    luau::reply(request, Message::StudioSettingsState(state));
}

pub static NAME_STORE: std::sync::OnceLock<[u32; 5]> = std::sync::OnceLock::new();

/// ColorPickerPopupController stores an int in the session, where ColorApplier reads
/// it. This is INameValueStoreManager, independent of the user's QSettings.
fn pick_color(number: i32) -> Result<(), String> {
    let store = NAME_STORE
        .get()
        .ok_or("this Studio's color store is unknown")?;
    let [map, find, get, key, vtable] = store.map(|r| base() + r as usize);
    // SAFETY: prep identifies Studio's service accessors and key. Like the consumers, use
    // the borrowed service on the main thread only. Verify its concrete type before set.
    let store = unsafe {
        let find: extern "C-unwind" fn(usize) -> usize = std::mem::transmute(find);
        let get: extern "C-unwind" fn(usize) -> usize = std::mem::transmute(get);
        let map = *(map as *const usize);
        if map == 0 {
            return Err("Studio service map unavailable".into());
        }
        let entry = find(map);
        if entry == 0 {
            return Err("Studio container unavailable".into());
        }
        let container = get(entry);
        if container == 0 {
            return Err("Studio container empty".into());
        }
        let resolve: extern "C-unwind" fn(usize, usize) -> usize =
            std::mem::transmute(*(container as *const *const usize).read().add(1));
        let store = resolve(container, key);
        if store == 0 || *(store as *const usize) != vtable {
            return Err("Studio did not resolve NameValueStoreManager".into());
        }
        store
    };
    let int: extern "C-unwind" fn(&mut [usize; 2], i32) =
        qt::bind_dyn("Qt5Core.dll", "??0QVariant@@QEAA@H@Z")?;
    let drop: extern "C-unwind" fn(&mut [usize; 2]) =
        qt::bind_dyn("Qt5Core.dll", "??1QVariant@@QEAA@XZ")?;
    qt::with_string("actionColorSelector", |group| {
        qt::with_string("user_value", |key| {
            // SAFETY: INameValueStoreManager::set(QString, QString, QVariant), slot 1,
            // with both QString references and the QVariant alive through the call.
            let set: extern "C-unwind" fn(usize, *const c_void, *const c_void, &[usize; 2]) =
                unsafe { std::mem::transmute(*(vtable as *const usize).add(1)) };
            let mut value = [0; 2];
            int(&mut value, number);
            set(store, group, key, &value);
            drop(&mut value);
            crate::trace::line(format_args!(
                "color: actionColorSelector/user_value {number}"
            ));
        })
    })?
}

/// Studio keeps RobloxSettingsDialog from its first opening (SettingsAction's [+0xf0]) and writes
/// its Geometry and SplitterState only in its destructor (0x074fe5d0), at exit: the values the
/// shell's dialog last held, read back by later openings.
static HELD: Mutex<Vec<(String, Value)>> = Mutex::new(Vec::new());

/// The held values reach QSettings, as the dialog's destructor writes them. Main thread, before
/// the engine's exit.
pub fn exit() {
    let held = std::mem::take(&mut *HELD.lock().unwrap_or_else(|e| e.into_inner()));
    if !held.is_empty() {
        // SAFETY: Studio's main thread.
        unsafe { written(qt::settings(&[], &held)) };
    }
}

fn written(r: Result<Vec<(bool, Vec<u8>)>, String>) {
    if let Err(e) = r {
        crate::trace::line(format_args!("studio settings: qsettings {e}"));
    }
}

/// `{"open": natives, "keys": [...], "stored": [...]}`, `{"reset": natives}`, `{"save": natives}`
/// and `{"qsettings": [[key, value]...]}` run on the main thread; `{"hold": [[key, bytes]...]}`
/// keeps values for the exit; values are read and written by the standalone session's Luau.
pub fn request(request: u64, body: &str) -> Result<(), String> {
    let v: Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
    if let Some(about) = v.get("about") {
        let getters = <[u32; 3]>::deserialize(about).map_err(|e| e.to_string())?;
        return qt::on_main(move || {
            let [channel, contact, privacy] = getters.map(|rva| base() + rva as usize);
            // SAFETY: AboutStudioDialog reads a borrowed std::string for the channel and
            // two QString values for its links. Prep verifies each getter independently.
            let data = unsafe {
                let get: unsafe extern "C-unwind" fn() -> usize = std::mem::transmute(channel);
                json!([
                    crate::beta_features::string(get()),
                    qt::static_string(contact).ok(),
                    qt::static_string(privacy).ok()
                ])
            };
            answer(request, &json!({ "about": data }).to_string());
        });
    }
    if let Some(query) = v.get("font") {
        let query = fonts::Query::deserialize(query).map_err(|e| e.to_string())?;
        return qt::on_main(move || match query.read() {
            Ok(data) => answer(request, &json!({ "font": data }).to_string()),
            Err(e) => luau::fail(request, &e),
        });
    }
    if let Some(color) = v.get("color") {
        let n = i32::deserialize(color).map_err(|e| e.to_string())?;
        return qt::on_main(move || match pick_color(n) {
            Ok(()) => answer(request, "{}"),
            Err(e) => luau::fail(request, &e),
        });
    }
    let natives = |k: &str| Natives::deserialize(&v[k]).map_err(|e| e.to_string());
    if v.get("open").is_some() {
        let n = natives("open")?;
        let keys: Vec<String> = Vec::deserialize(&v["keys"]).unwrap_or_default();
        let theme = Theme::deserialize(&v["theme"]).map_err(|e| e.to_string())?;
        let language = Language::deserialize(&v["language"]).map_err(|e| e.to_string())?;
        let stored: Vec<String> = Vec::deserialize(&v["stored"]).unwrap_or_default();
        return qt::on_main(move || {
            // SAFETY: the release's own registry, walked with its own layouts on the main
            // thread, as RobloxSettingsDialog walks it; QSettings on the main thread.
            let (mut state, read) = unsafe {
                (
                    open(&n, &keys, &theme, &language),
                    qt::settings(&stored, &[]),
                )
            };
            let held = HELD.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let read = (stored.iter().zip(read.unwrap_or_default())).map(|(k, r)| {
                held.iter()
                    .find(|h| &h.0 == k)
                    .map_or(json!(r), |h| json!([false, h.1]))
            });
            state["stored"] = read.collect();
            state["live"] = (!held.is_empty()).into();
            answer(request, &state.to_string());
        });
    }
    if let Some(held) = v.get("hold") {
        *HELD.lock().unwrap_or_else(|e| e.into_inner()) =
            Vec::deserialize(held).map_err(|e| e.to_string())?;
        answer(request, "{}");
        return Ok(());
    }
    if let Some(set) = v.get("qsettings") {
        let set: Vec<(String, Value)> = Vec::deserialize(set).map_err(|e| e.to_string())?;
        return qt::on_main(move || {
            // SAFETY: Studio's main thread.
            unsafe { written(qt::settings(&[], &set)) };
            answer(request, "{}");
        });
    }
    if let Some(apply) = v.get("apply") {
        let theme = Theme::deserialize(&apply["theme"]).map_err(|e| e.to_string())?;
        let name = apply["name"].as_str().unwrap_or_default().to_owned();
        return qt::on_main(move || {
            let [manager, find, apply] = theme.natives.map(|rva| base() + rva as usize);
            // SAFETY: the theme manager's getter, find-by-name and apply, called as the Theme
            // item's change handler calls them; a name it does not know applies nothing.
            unsafe {
                let manager =
                    std::mem::transmute::<usize, extern "C-unwind" fn() -> usize>(manager)();
                let find: extern "C-unwind" fn(usize, *const c_void) -> usize =
                    std::mem::transmute(find);
                let apply: extern "C-unwind" fn(usize, usize, bool) = std::mem::transmute(apply);
                let _ = qt::with_string(&name, |s| match find(manager, s) {
                    0 => {}
                    theme => apply(manager, theme, true),
                });
            }
            answer(request, "{}");
        });
    }
    if let Some(r) = v.get("restart") {
        let (lookup, question, title, text) =
            <([u32; 5], [u32; 2], String, String)>::deserialize(r).map_err(|e| e.to_string())?;
        return qt::on_main(move || {
            let outcome = crate::beta_features::restart(lookup, question, &title, &text);
            crate::trace::line(format_args!(
                "studio settings: restart question {outcome:?}"
            ));
            answer(request, "{}");
        });
    }
    for (key, member) in [("reset", 1), ("save", 2)] {
        if v.get(key).is_some() {
            let n = natives(key)?;
            return qt::on_main(move || {
                // SAFETY: the store's getter and member, as onReset and closeEvent call them.
                unsafe {
                    let get: extern "C-unwind" fn() -> usize =
                        std::mem::transmute(base() + n.store[0] as usize);
                    let call: extern "C-unwind" fn(usize) =
                        std::mem::transmute(base() + n.store[member] as usize);
                    call(get());
                }
                answer(request, "{}");
            });
        }
    }
    luau::submit(
        request,
        Job::Lua {
            name: "studioSettings",
            args: body.into(),
            raw: Raw(Vec::new()),
        },
    );
    Ok(())
}

/// A setting's value as its descriptor's GetSet holds it.
pub enum Setting {
    Bool(bool),
    Number(f64),
    Color([f32; 3]),
    /// A string, or QDir::absolutePath (0x7515d30).
    Text(String),
    /// The displayed text and the actual family, face, point size and effects for QFontDialog.
    Font(String, String, String, i32, bool, bool),
}

pub enum Input {
    Numbers([f64; 3]),
    Text(String),
    Font(String, String, i32, bool, bool),
}

/// The setting the descriptor at `descriptor` describes, read through its GetSet as Studio's
/// settings dialog reads it, after `new` is written through it when given. Studio's own items
/// read and write past what a script may touch (some need RobloxEngine) or hold (QFont, QDir).
///
/// # Safety
/// `instance` is the live settings object the descriptor describes, and `getset` is the spec's
/// GetSet offsets: its place in the descriptor, then its getter and setter in its vtable.
pub unsafe fn setting(
    instance: usize,
    descriptor: u32,
    kind: &str,
    [held, get, set]: [u32; 3],
    new: Option<Input>,
) -> Result<Setting, String> {
    use std::mem::transmute;
    // SAFETY: the descriptor's GetSet and its slots, called as the descriptor's own fromString
    // and writeValue call them.
    let getset = unsafe { *((base() + (descriptor + held) as usize) as *const usize) };
    let slot = |at: u32| unsafe { *(*(getset as *const *const usize)).add(at as usize / 8) };
    if let Some(input) = new {
        // set(getset, instance, &value).
        let mut held = [0u64; 2];
        // SAFETY: the 16 bytes of `held`, aligned for a QFont.
        let value: &mut [u8; 16] = unsafe { &mut *held.as_mut_ptr().cast() };
        let gui = "Qt5Gui.dll";
        use Input::{Numbers, Text};
        let mut text;
        let mut string = None;
        let mut changed = true;
        match (kind, input) {
            ("bool", Numbers(v)) => value[0] = u8::from(v[0] != 0.),
            ("int", Numbers(v)) => value[..4].copy_from_slice(&(v[0] as i32).to_le_bytes()),
            ("float", Numbers(v)) => value[..4].copy_from_slice(&(v[0] as f32).to_le_bytes()),
            ("double", Numbers(v)) => value[..8].copy_from_slice(&v[0].to_le_bytes()),
            ("Color3", Numbers(v)) => (0..3).for_each(|i| {
                value[4 * i..4 * i + 4].copy_from_slice(&(v[i] as f32).to_le_bytes())
            }),
            ("QFont", Input::Font(family, style, size, strike, underline)) => {
                // FontPropertyItem::fontSelected only sets a changed QFont (0x7518dc1).
                let different: extern "C-unwind" fn(*const u8, *const u8) -> bool =
                    qt::bind_dyn(gui, "??9QFont@@QEBA_NAEBV0@@Z")?;
                let drop_font: extern "C-unwind" fn(*mut u64) =
                    qt::bind_dyn(gui, "??1QFont@@QEAA@XZ")?;
                fonts::select(value, &family, &style, size, strike, underline)?;
                let read: extern "C-unwind" fn(usize, *mut u64, usize) -> *mut u64 =
                    unsafe { transmute(slot(get)) };
                let mut old = [0u64; 2];
                read(getset, old.as_mut_ptr(), instance);
                changed = different(value.as_ptr(), old.as_ptr().cast());
                drop_font(old.as_mut_ptr());
            }
            // Studio's script zoom (fn_084008e0): the font it holds, at `v[0]` points.
            ("QFont", Numbers(v)) => {
                let f: extern "C-unwind" fn(usize, *mut u8, usize) -> *mut u8 =
                    unsafe { transmute(slot(get)) };
                f(getset, value.as_mut_ptr(), instance);
                let size = "?setPointSize@QFont@@QEAAXH@Z";
                qt::bind_dyn::<extern "C-unwind" fn(*mut u8, i32)>(gui, size)?(
                    value.as_mut_ptr(),
                    v[0] as i32,
                );
            }
            ("string", Text(new)) => {
                // The engine reads 16 bytes of a string's text however short it is.
                let len = new.len();
                text = new.into_bytes();
                text.resize(len + 32, 0);
                string = Some([text.as_ptr() as usize, 0, len, len + 16]);
            }
            // AppPropertyItem::fileSelected (0x7513c20) stores QDir(file).
            ("QDir", Text(path)) => {
                let init: extern "C-unwind" fn(*mut u8, *const std::ffi::c_void) -> *mut u8 =
                    qt::bind_dyn("Qt5Core.dll", "??0QDir@@QEAA@AEBVQString@@@Z")?;
                qt::with_string(&path, |s| init(value.as_mut_ptr(), s))?;
            }
            _ => return Err(format!("no {kind} editor")),
        }
        let f: extern "C-unwind" fn(usize, usize, *const u8) = unsafe { transmute(slot(set)) };
        if changed {
            let string = string.as_ref().map(|s| s.as_ptr().cast());
            f(getset, instance, string.unwrap_or(value.as_ptr()));
        }
        if kind == "QFont" {
            qt::bind_dyn::<extern "C-unwind" fn(*mut u8)>(gui, "??1QFont@@QEAA@XZ")?(
                value.as_mut_ptr(),
            );
        } else if kind == "QDir" {
            qt::bind_dyn::<extern "C-unwind" fn(*mut u8)>("Qt5Core.dll", "??1QDir@@QEAA@XZ")?(
                value.as_mut_ptr(),
            );
        }
    }
    // A value of 8 bytes or less comes back in a register, as the bool, int and float
    // descriptors' writeValue reads it; a larger one through a hidden pointer after the GetSet.
    let small = |f| unsafe { transmute::<usize, extern "C-unwind" fn(usize, usize) -> u64>(f) };
    Ok(match kind {
        "bool" => Setting::Bool(small(slot(get))(getset, instance) as u8 != 0),
        "int" => Setting::Number(f64::from(small(slot(get))(getset, instance) as i32)),
        "float" => Setting::Number(f64::from(unsafe {
            transmute::<usize, extern "C-unwind" fn(usize, usize) -> f32>(slot(get))(
                getset, instance,
            )
        })),
        "double" => Setting::Number(unsafe {
            transmute::<usize, extern "C-unwind" fn(usize, usize) -> f64>(slot(get))(
                getset, instance,
            )
        }),
        "Color3" | "QDir" | "QFont" | "string" => {
            let mut out = [0u64; 4];
            let f: extern "C-unwind" fn(usize, *mut u64, usize) -> *mut u64 =
                unsafe { transmute(slot(get)) };
            f(getset, out.as_mut_ptr(), instance);
            let v = out.as_ptr() as usize;
            let (core, gui) = ("Qt5Core.dll", "Qt5Gui.dll");
            let (setting, module, free) = match kind {
                "Color3" => {
                    let c = v as *const f32;
                    return Ok(Setting::Color(std::array::from_fn(|i| unsafe {
                        *c.add(i)
                    })));
                }
                "string" => {
                    let text = unsafe { crate::beta_features::string(v) };
                    if out[3] >= 16 {
                        unsafe { crate::luau::members::free(out[0] as usize, out[3] as usize + 1) };
                    }
                    return Ok(Setting::Text(text));
                }
                "QDir" => (
                    qstring(v, core, "?absolutePath@QDir@@QEBA?AVQString@@XZ").map(Setting::Text),
                    core,
                    "??1QDir@@QEAA@XZ",
                ),
                _ => (font(v), gui, "??1QFont@@QEAA@XZ"),
            };
            qt::bind_dyn::<extern "C-unwind" fn(usize)>(module, free)?(v);
            setting?
        }
        _ => return Err(format!("no {kind} reader")),
    })
}

/// A QString-returning const member of the Qt value at `v`, as text.
fn qstring(v: usize, module: &str, name: &str) -> Result<String, String> {
    let f: extern "C-unwind" fn(usize, *mut usize) -> *mut usize = qt::bind_dyn(module, name)?;
    let free: extern "C-unwind" fn(*mut usize) =
        qt::bind_dyn("Qt5Core.dll", "??1QString@@QEAA@XZ")?;
    let mut s = 0usize;
    f(v, &mut s);
    // SAFETY: `s` is the QString just returned, freed after it is read.
    let text = unsafe { qt::borrowed((&raw const s).cast()) };
    free(&mut s);
    Ok(text)
}

/// The font item's text (fn_07518ab0) for the QFont at `v`: `family : <size>pt`, then each
/// style it has, else `, Normal`.
fn font(v: usize) -> Result<Setting, String> {
    let gui = "Qt5Gui.dll";
    let int = |name: &str| {
        Ok::<_, String>(qt::bind_dyn::<extern "C-unwind" fn(usize) -> i32>(
            gui, name,
        )?(v))
    };
    let flag = |name: &str| {
        Ok::<_, String>(qt::bind_dyn::<extern "C-unwind" fn(usize) -> bool>(
            gui, name,
        )?(v))
    };
    let family = qstring(v, gui, "?family@QFont@@QEBA?AVQString@@XZ")?;
    let size = int("?pointSize@QFont@@QEBAHXZ")?;
    let mut t = format!("{family} : {size}pt");
    let underline = flag("?underline@QFont@@QEBA_NXZ")?;
    let strike = flag("?strikeOut@QFont@@QEBA_NXZ")?;
    let styles = [
        (int("?weight@QFont@@QEBAHXZ")? > 57, ", Bold"),
        (underline, ", Underline"),
        (int("?style@QFont@@QEBA?AW4Style@1@XZ")? != 0, ", Italic"),
        (strike, ", Strikeout"),
    ];
    styles.iter().filter(|s| s.0).for_each(|s| t.push_str(s.1));
    if !styles.iter().any(|s| s.0) {
        t.push_str(", Normal");
    }
    Ok(Setting::Font(
        t,
        family,
        fonts::style_string(v)?,
        fonts::points(v, size)?,
        strike,
        underline,
    ))
}

/// Studio's Theme item, as renium-prep derives it: its descriptor's global, the theme manager's
/// getter, find-by-name and apply, the default's text and context, the format of a theme
/// name's text and the themes after the default.
#[derive(Deserialize)]
struct Theme {
    descriptor: u32,
    natives: [u32; 3],
    system: String,
    context: u32,
    name: String,
    names: Vec<String>,
}

/// Studio's Language item: its descriptor's global, the function returning its locale codes
/// and names, and its default's text and context.
#[derive(Deserialize)]
struct Language {
    descriptor: u32,
    table: u32,
    system: String,
    context: u32,
}

/// The headers, their categories and the entries their gates show, with each descriptor's
/// RVA, the dialog's own texts by key, and the Theme item's descriptor and choices.
unsafe fn open(n: &Natives, keys: &[String], theme: &Theme, language: &Language) -> Value {
    let b = base();
    let read = |p: usize| unsafe { *(p as *const usize) };
    let field = |p: usize, offset: u32| p + offset as usize;
    let vector = |p: usize| (read(p), read(p + 8));
    let tr = |context: u32, key: *const c_char, default| {
        qt::tr(b + n.context[context as usize] as usize, key, default).unwrap_or_default()
    };
    let key = |p: usize| unsafe { CStr::from_ptr(p as *const c_char) }.to_string_lossy();
    // SAFETY: functions of the host image, with the signatures their callers use.
    let (registry, gate, visible) = unsafe {
        (
            std::mem::transmute::<usize, extern "C-unwind" fn() -> usize>(b + n.registry as usize),
            std::mem::transmute::<usize, extern "C-unwind" fn() -> bool>(b + n.gate as usize),
            std::mem::transmute::<usize, extern "C-unwind" fn(usize) -> bool>(
                b + n.visible as usize,
            ),
        )
    };
    let [header_size, categories, category_size, entries] = n.groups;
    let [
        entry_size,
        name,
        tooltip,
        default,
        has_default,
        descriptor,
        restart,
        kind,
    ] = n.entry;
    // SAFETY: a FastFlag byte of the host image.
    let defaults = unsafe { *((b + n.defaults as usize) as *const u8) } != 0;
    let mut headers = Vec::new();
    let (mut h, end) = vector(registry());
    while h < end {
        let mut list = Vec::new();
        // Header filtering (0x75038e0) walks the registry before the tree's
        // visibility gates. Keep its translated names separate from the items.
        let mut search = String::new();
        let mut index = |key: usize, default| {
            if let Some(meta) = n.filter_context
                && let Ok(label) = qt::tr(b + meta as usize, key as _, default)
            {
                search.push_str(&label);
                search.push('\0');
            }
        };
        let (mut c, end) = vector(field(h, categories));
        while c < end {
            index(read(c), None);
            let mut rows = Vec::new();
            let (mut e, end) = vector(field(c, entries));
            while e < end {
                // SAFETY: an entry of the registry, read at the offsets its tree reads.
                let (shown, default, restart) = unsafe {
                    let shown = match *(field(e, kind) as *const i32) {
                        0 => visible(read(field(e, descriptor))),
                        1 => gate(),
                        _ => true,
                    };
                    let default = (defaults && *(field(e, has_default) as *const u8) != 0)
                        .then(|| *(field(e, default) as *const f64));
                    (shown, default, *(field(e, restart) as *const i32))
                };
                let label = read(field(e, name));
                index(label, default);
                if shown {
                    let tip = read(field(e, tooltip));
                    let property = read(field(e, descriptor));
                    // PropertyItem::updateFlags (0x7511b2c) and the item handlers check the
                    // descriptor itself. Reading a value does not imply it has a setter.
                    let read_only = property == 0
                        || n.read_only.is_some_and(|offset| {
                            // SAFETY: this live registry descriptor has the vtable used by the
                            // release's AppPropertyItem. Its predicate takes only this.
                            let check: extern "C-unwind" fn(usize) -> bool =
                                unsafe { std::mem::transmute(read(field(read(property), offset))) };
                            check(property)
                        });
                    rows.push(json!({
                        "name": tr(2, label as _, default),
                        "tooltip": if tip == 0 { String::new() } else { tr(2, tip as _, None) },
                        "restart": restart,
                        "descriptor": property.wrapping_sub(b),
                        "read_only": read_only,
                    }));
                }
                e += entry_size as usize;
            }
            list.push(json!({
                "key": key(read(c)),
                "text": tr(1, read(c) as _, None),
                "entries": rows,
            }));
            c += category_size as usize;
        }
        headers.push(json!({
            "key": key(read(h)),
            "text": tr(1, read(h) as _, None),
            "search": n.filter_context.map(|_| search),
            "categories": list,
        }));
        h += header_size as usize;
    }
    let mut text: Map<String, Value> = keys
        .iter()
        .filter_map(|k| {
            let c = CString::new(k.as_str()).ok()?;
            Some((k.clone(), tr(0, c.as_ptr(), None).into()))
        })
        .collect();
    let translate = |meta: usize, key: &str| {
        let c = CString::new(key).unwrap_or_default();
        qt::tr(meta, c.as_ptr(), None).unwrap_or_default()
    };
    if let Ok(object) = qt::bind_dyn("Qt5Core.dll", "?staticMetaObject@QObject@@2UQMetaObject@@B") {
        let caption = "Select Text Editor";
        text.insert(caption.into(), translate(object, caption).into());
    }
    let [meta, choose] = n.app;
    // SAFETY: the fast flag tested by AppPropertyItem's display method.
    let empty = if unsafe { *((b + choose as usize) as *const u8) } != 0 {
        "ChooseApp"
    } else {
        "SystemDefault"
    };
    for key in [empty, "ApplicationNotFound1"] {
        let label = translate(
            b + meta as usize,
            &format!("Studio.LiveSync.PropertyItems.{key}"),
        );
        text.insert(key.to_owned(), label.into());
    }
    // The editor's combo: the default under its PropertyItems text, then each theme under
    // its PropertyEnum text.
    let items: Vec<[String; 2]> = std::iter::once([
        theme.system.clone(),
        translate(
            b + theme.context as usize,
            "Studio.App.PropertyItems.DefaultTheme",
        ),
    ])
    .chain(theme.names.iter().map(|t| {
        [
            t.clone(),
            translate(b + n.context[1] as usize, &theme.name.replace("{}", t)),
        ]
    }))
    .collect();
    // The Language editor's combo: the default with no value, then each locale code under its
    // name, from the static vector of QString pairs the table function returns.
    let table: extern "C-unwind" fn() -> *const [usize; 2] =
        unsafe { std::mem::transmute(b + language.table as usize) };
    let [mut at, end] = unsafe { *table() };
    let mut locale_names = vec![String::new()];
    let mut languages = vec![[
        String::new(),
        translate(b + language.context as usize, &language.system),
    ]];
    while at < end {
        // SAFETY: a pair of live QStrings, each stored as its d-pointer.
        let item = unsafe { [qt::borrowed(at as _), qt::borrowed((at + 8) as _)] };
        locale_names.push(qt::locale_name(&item[0]).unwrap_or_else(|_| item[0].clone()));
        languages.push(item);
        at += 16;
    }
    json!({
        "headers": headers,
        "interval": qt::keyboard_interval(),
        "text": text,
        "theme": {
            "descriptor": read(b + theme.descriptor as usize).wrapping_sub(b),
            "items": items,
        },
        "language": {
            "descriptor": read(b + language.descriptor as usize).wrapping_sub(b),
            "items": languages,
            "locale_names": locale_names,
        },
    })
}
