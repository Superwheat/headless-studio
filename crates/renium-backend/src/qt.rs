//! The engine's Qt main thread, reached only through Qt's exported API.
//!
//! Every entry point is a public export of the bundle's Qt 5 modules, resolved by its exact
//! mangled name. Work runs on the main thread through `QMetaObject::invokeMethodImpl` with a
//! queued connection to `qApp`, carrying a bridge-owned `QtPrivate::QSlotObjectBase`.
//! Documents open through `QEvent::FileOpen`, which the engine handles with an application
//! event filter; save and shutdown trigger the engine's own `QAction`s, found by object name.
pub(crate) mod performance;
mod script_tabs;

use crate::speed::Speed;
use crate::trace::line;
use core::ffi::{c_char, c_int, c_void};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::*};
use windows_sys::Win32::System::Diagnostics::Debug::CONTEXT;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

type QObject = *mut c_void;
/// `QString` and `QByteArray`: one pointer to implicitly shared `QArrayData`.
#[repr(C)]
struct Shared(*mut ArrayData);

#[repr(C)]
pub(crate) struct ArrayData {
    ref_: AtomicI32,
    size: c_int,
    alloc: u32,
    offset: isize,
}

/// `QList<T*>`'s `QListData::Data`.
#[repr(C)]
pub(crate) struct ListData {
    ref_: AtomicI32,
    alloc: c_int,
    begin: c_int,
    end: c_int,
    array: [*mut c_void; 1],
}

type ImplFn =
    unsafe extern "C-unwind" fn(c_int, *mut SlotObject, QObject, *mut *mut c_void, *mut bool);

/// Layout of `QtPrivate::QSlotObjectBase` followed by the bridge's payload.
#[repr(C)]
struct SlotObject {
    ref_: AtomicI32,
    impl_: ImplFn,
    work: Option<Box<dyn FnOnce() + Send>>,
}

struct Qt {
    app: *mut QObject,
    post_event: unsafe extern "C" fn(QObject, *mut c_void, c_int),
    invoke: unsafe extern "C" fn(QObject, *mut SlotObject, c_int, *mut c_void) -> bool,
    from_utf8: unsafe extern "C" fn(*mut Shared, *const c_char, c_int) -> *mut Shared,
    to_utf8: unsafe extern "C" fn(*const Shared, *mut Shared) -> *mut Shared,
    deallocate: unsafe extern "C" fn(*mut ArrayData, usize, usize),
    object_name: unsafe extern "C" fn(QObject, *mut Shared) -> *mut Shared,
    find_children:
        unsafe extern "C" fn(QObject, *const Shared, *const c_void, *mut *mut ListData, c_int),
    file_open_event: unsafe extern "C" fn(*mut c_void, *const Shared) -> *mut c_void,
    all_widgets: unsafe extern "C" fn(*mut *mut ListData) -> *mut *mut ListData,
    action_text: unsafe extern "C" fn(QObject, *mut Shared) -> *mut Shared,
    widget_actions: unsafe extern "C" fn(QObject, *mut *mut ListData) -> *mut *mut ListData,
    action_activate: unsafe extern "C-unwind" fn(QObject, c_int),
    action_enabled: unsafe extern "C" fn(QObject) -> bool,
    action_meta: *const c_void,
    widget_find: unsafe extern "C" fn(usize) -> QObject,
    object_new: unsafe extern "C" fn(QObject, QObject) -> QObject,
    install_filter: unsafe extern "C" fn(QObject, QObject),
    event_new: unsafe extern "C" fn(*mut c_void, c_int) -> *mut c_void,
    set_fixed_size: unsafe extern "C" fn(QObject, c_int, c_int),
    minimum_size: unsafe extern "C" fn(QObject, &mut [u32; 2]),
    maximum_size: unsafe extern "C" fn(QObject, &mut [u32; 2]),
    show_widget: unsafe extern "C" fn(QObject),
    hide_widget: unsafe extern "C" fn(QObject),
    widget_visible: unsafe extern "C" fn(QObject) -> bool,
    class_name: unsafe extern "C" fn(*const c_void) -> *const c_char,
    malloc: unsafe extern "C" fn(usize) -> *mut c_void,
    get_and_ref: unsafe extern "C" fn(QObject) -> *const [AtomicI32; 2],
    free: unsafe extern "C" fn(*const c_void),
}

// SAFETY: function pointers and addresses of exports that live for the process lifetime.
unsafe impl Send for Qt {}
unsafe impl Sync for Qt {}

static QT: OnceLock<Qt> = OnceLock::new();

/// `QObject::connect`, as the program calls it.
pub const CONNECT: &str = "?connectImpl@QObject@@CA?AVConnection@QMetaObject@@PEBV1@PEAPEAX01PEAVQSlotObjectBase@QtPrivate@@W4ConnectionType@Qt@@PEBHPEBU3@@Z";

pub fn export(module: &str, name: &str) -> Result<*const c_void, String> {
    let wide: Vec<u16> = module.encode_utf16().chain([0]).collect();
    // SAFETY: modules the host imports at load time; names are NUL-terminated below.
    let handle = unsafe { GetModuleHandleW(wide.as_ptr()) };
    if handle.is_null() {
        return Err(format!("{module} is not loaded"));
    }
    let c = std::ffi::CString::new(name).unwrap();
    unsafe { GetProcAddress(handle, c.as_ptr() as _) }
        .map(|f| f as *const c_void)
        .ok_or_else(|| format!("{module} does not export {name}"))
}

macro_rules! bind {
    ($module:literal, $name:literal) => {
        // SAFETY: the export's documented signature, matched by its mangled name.
        unsafe { std::mem::transmute_copy(&export($module, $name)?) }
    };
}

fn resolve() -> Result<Qt, String> {
    Ok(Qt {
        app: export("Qt5Core.dll", "?self@QCoreApplication@@0PEAV1@EA")? as *mut QObject,
        post_event: bind!(
            "Qt5Core.dll",
            "?postEvent@QCoreApplication@@SAXPEAVQObject@@PEAVQEvent@@H@Z"
        ),
        invoke: bind!(
            "Qt5Core.dll",
            "?invokeMethodImpl@QMetaObject@@CA_NPEAVQObject@@PEAVQSlotObjectBase@QtPrivate@@W4ConnectionType@Qt@@PEAX@Z"
        ),
        from_utf8: bind!("Qt5Core.dll", "?fromUtf8@QString@@SA?AV1@PEBDH@Z"),
        to_utf8: bind!("Qt5Core.dll", "?toUtf8@QString@@QEBA?AVQByteArray@@XZ"),
        deallocate: bind!("Qt5Core.dll", "?deallocate@QArrayData@@SAXPEAU1@_K1@Z"),
        object_name: bind!("Qt5Core.dll", "?objectName@QObject@@QEBA?AVQString@@XZ"),
        find_children: bind!(
            "Qt5Core.dll",
            "?qt_qFindChildren_helper@@YAXPEBVQObject@@AEBVQString@@AEBUQMetaObject@@PEAV?$QList@PEAX@@V?$QFlags@W4FindChildOption@Qt@@@@@Z"
        ),
        file_open_event: bind!("Qt5Gui.dll", "??0QFileOpenEvent@@QEAA@AEBVQString@@@Z"),
        all_widgets: bind!(
            "Qt5Widgets.dll",
            "?allWidgets@QApplication@@SA?AV?$QList@PEAVQWidget@@@@XZ"
        ),
        action_text: bind!("Qt5Widgets.dll", "?text@QAction@@QEBA?AVQString@@XZ"),
        widget_actions: bind!(
            "Qt5Widgets.dll",
            "?actions@QWidget@@QEBA?AV?$QList@PEAVQAction@@@@XZ"
        ),
        action_activate: bind!(
            "Qt5Widgets.dll",
            "?activate@QAction@@QEAAXW4ActionEvent@1@@Z"
        ),
        action_enabled: bind!("Qt5Widgets.dll", "?isEnabled@QAction@@QEBA_NXZ"),
        action_meta: export(
            "Qt5Widgets.dll",
            "?staticMetaObject@QAction@@2UQMetaObject@@B",
        )?,
        widget_find: bind!("Qt5Widgets.dll", "?find@QWidget@@SAPEAV1@_K@Z"),
        object_new: bind!("Qt5Core.dll", "??0QObject@@QEAA@PEAV0@@Z"),
        install_filter: bind!("Qt5Core.dll", "?installEventFilter@QObject@@QEAAXPEAV1@@Z"),
        event_new: bind!("Qt5Core.dll", "??0QEvent@@QEAA@W4Type@0@@Z"),
        set_fixed_size: bind!("Qt5Widgets.dll", "?setFixedSize@QWidget@@QEAAXHH@Z"),
        minimum_size: bind!("Qt5Widgets.dll", "?minimumSize@QWidget@@QEBA?AVQSize@@XZ"),
        maximum_size: bind!("Qt5Widgets.dll", "?maximumSize@QWidget@@QEBA?AVQSize@@XZ"),
        show_widget: bind!("Qt5Widgets.dll", "?show@QWidget@@QEAAXXZ"),
        hide_widget: bind!("Qt5Widgets.dll", "?hide@QWidget@@QEAAXXZ"),
        widget_visible: bind!("Qt5Widgets.dll", "?isVisible@QWidget@@QEBA_NXZ"),
        class_name: bind!("Qt5Core.dll", "?className@QMetaObject@@QEBAPEBDXZ"),
        // Qt frees posted events with the C runtime's operator delete.
        malloc: bind!("ucrtbase.dll", "malloc"),
        get_and_ref: bind!(
            "Qt5Core.dll",
            "?getAndRef@ExternalRefCountData@QtSharedPointer@@SAPEAU12@PEBVQObject@@@Z"
        ),
        // Qt's operator delete: the host's rbxDeallocate, else the C runtime's free.
        // SAFETY: the host module's export, with free's signature.
        free: match unsafe {
            GetProcAddress(
                GetModuleHandleW(std::ptr::null()),
                c"rbxDeallocate".as_ptr().cast(),
            )
        } {
            Some(f) => unsafe {
                std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    unsafe extern "C" fn(*const c_void),
                >(f)
            },
            None => bind!("ucrtbase.dll", "free"),
        },
    })
}

fn qt() -> Result<&'static Qt, String> {
    if let Some(q) = QT.get() {
        return Ok(q);
    }
    let q = resolve()?;
    Ok(QT.get_or_init(|| q))
}

impl Qt {
    fn string(&self, s: &str) -> Shared {
        let mut out = Shared(std::ptr::null_mut());
        // SAFETY: static QString::fromUtf8 with a hidden return slot.
        unsafe { (self.from_utf8)(&mut out, s.as_ptr() as _, s.len() as c_int) };
        out
    }

    fn release(&self, s: Shared, element: usize) {
        // SAFETY: the reference this bridge holds; static data has a negative count.
        unsafe {
            let d = s.0;
            if !d.is_null() && (*d).ref_.load(Relaxed) > 0 && (*d).ref_.fetch_sub(1, AcqRel) == 1 {
                (self.deallocate)(d, element, 8);
            }
        }
    }

    fn text(&self, s: Shared) -> String {
        let mut bytes = Shared(std::ptr::null_mut());
        // SAFETY: QString::toUtf8 into a hidden return slot; data follows its offset.
        let text = unsafe {
            (self.to_utf8)(&s, &mut bytes);
            let d = bytes.0;
            let data = (d as *const u8).offset((*d).offset);
            String::from_utf8_lossy(std::slice::from_raw_parts(data, (*d).size as usize))
                .into_owned()
        };
        self.release(bytes, 1);
        self.release(s, 2);
        text
    }

    fn widgets(&self) -> Vec<QObject> {
        let mut widgets = std::ptr::null_mut();
        // SAFETY: QApplication::allWidgets returns a QList<QWidget*>.
        unsafe { (self.all_widgets)(&mut widgets) };
        self.list(widgets)
    }

    fn string_member(
        &self,
        obj: QObject,
        get: unsafe extern "C" fn(QObject, *mut Shared) -> *mut Shared,
    ) -> String {
        let mut text = Shared(std::ptr::null_mut());
        // SAFETY: const member of a live object returning QString through a hidden slot.
        unsafe { get(obj, &mut text) };
        self.text(text)
    }

    fn list(&self, d: *mut ListData) -> Vec<*mut c_void> {
        // SAFETY: a QList<T*> returned by Qt; elements lie between begin and end.
        unsafe {
            let items = std::slice::from_raw_parts(
                (*d).array.as_ptr().add((*d).begin as usize),
                ((*d).end - (*d).begin) as usize,
            )
            .to_vec();
            self.release_list(d);
            items
        }
    }

    unsafe fn release_list(&self, d: *mut ListData) {
        // SAFETY: caller has copied the elements and holds one reference to the list.
        unsafe {
            if (*d).ref_.load(Relaxed) > 0 && (*d).ref_.fetch_sub(1, AcqRel) == 1 {
                (self.deallocate)(d as _, 8, 8);
            }
        }
    }
}

unsafe extern "C-unwind" fn slot_impl(
    which: c_int,
    this: *mut SlotObject,
    _: QObject,
    _: *mut *mut c_void,
    _: *mut bool,
) {
    let _ours = crate::trace::Ours;
    match which {
        // Destroy: the last reference is gone.
        0 => drop(unsafe { Box::from_raw(this) }),
        // Call: on the receiver's thread, the engine's main thread.
        1 => {
            if let Some(work) = unsafe { (*this).work.take() } {
                work();
            }
        }
        _ => {}
    }
}

/// Run `work` on the engine's Qt main thread at its next event loop iteration.
pub fn on_main(work: impl FnOnce() + Send + 'static) -> Result<(), String> {
    invoke(work, 2)
}

/// The same, but at once if this is the main thread.
pub fn in_main(work: impl FnOnce() + Send + 'static) -> Result<(), String> {
    invoke(work, 0)
}

fn invoke(work: impl FnOnce() + Send + 'static, connection: c_int) -> Result<(), String> {
    let q = qt()?;
    // SAFETY: the application lives throughout the engine's event loop.
    unsafe { invoke_for(*q.app as usize, work, connection) }
}

/// # Safety
/// The receiver is a live QObject. Qt discards queued calls when it destroys the receiver.
pub(crate) unsafe fn invoke_for(
    receiver: usize,
    work: impl FnOnce() + Send + 'static,
    connection: c_int,
) -> Result<(), String> {
    let q = qt()?;
    let slot = Box::into_raw(Box::new(SlotObject {
        ref_: AtomicI32::new(1),
        impl_: slot_impl,
        work: Some(Box::new(work)),
    }));
    // SAFETY: a live receiver. Qt takes the slot object's reference.
    let ok = unsafe { (q.invoke)(receiver as QObject, slot, connection, std::ptr::null_mut()) };
    if ok {
        Ok(())
    } else {
        Err("QMetaObject::invokeMethod refused the call".into())
    }
}

/// Post `QFileOpenEvent(path)` to `qApp`; the engine's application event filter opens it.
pub fn open_file(path: &str) -> Result<(), String> {
    let q = qt()?;
    // Studio knows a recovery file only by a path as Qt writes it (0x7c72e20). By any other,
    // Ctrl+S would write into that file and never ask for one of the user's.
    let file = if path.contains("_AutoRecovery_") {
        q.string(&path.replace('\\', "/"))
    } else {
        q.string(path)
    };
    // QEvent (24 bytes) + QString + QUrl; the allocation leaves room to spare.
    // SAFETY: C runtime allocation that Qt deletes after delivery; constructor copies `file`.
    unsafe {
        let event = (q.malloc)(128);
        if event.is_null() {
            return Err("out of memory".into());
        }
        std::ptr::write_bytes(event as *mut u8, 0, 128);
        (q.file_open_event)(event, &file);
        (q.post_event)(*q.app, event, 0);
    }
    q.release(file, 2);
    line(format_args!("qt: FileOpen posted for {path}"));
    Ok(())
}

/// The text of a `QString` the caller only borrows.
///
/// # Safety
/// `s` points at a live `QString`.
pub unsafe fn borrowed(s: *const c_void) -> String {
    let Ok(q) = qt() else { return String::new() };
    // SAFETY: caller contract; `text` drops the reference taken here.
    unsafe {
        let d = *(s as *const *mut ArrayData);
        if (*d).ref_.load(Relaxed) > 0 {
            (*d).ref_.fetch_add(1, AcqRel);
        }
        q.text(Shared(d))
    }
}

/// The items of a `QStringList` the caller only borrows.
///
/// # Safety
/// `l` points at a live `QStringList`.
pub unsafe fn borrowed_list(l: *const c_void) -> Vec<String> {
    let Ok(q) = qt() else { return Vec::new() };
    // SAFETY: caller contract; `list` drops the reference taken here, and each QString is
    // stored in place as its d-pointer.
    unsafe {
        let d = *(l as *const *mut ListData);
        if (*d).ref_.load(Relaxed) > 0 {
            (*d).ref_.fetch_add(1, AcqRel);
        }
        q.list(d)
            .iter()
            .map(|item| borrowed(item as *const *mut c_void as *const c_void))
            .collect()
    }
}

/// An owned `QString` holding `s`, for an argument the callee takes by value and destroys.
pub fn new_string(s: &str) -> Result<*mut c_void, String> {
    Ok(qt()?.string(s).0.cast())
}

/// The same, or a null one, which Qt tells from an empty one.
pub fn nullable_string(s: Option<&str>) -> *mut c_void {
    let mut out = Shared(std::ptr::null_mut());
    let (at, n) = s.map_or((std::ptr::null(), 0), |s| (s.as_ptr(), s.len()));
    if let Ok(q) = qt() {
        // SAFETY: static QString::fromUtf8 with a hidden return slot; it takes null for no text.
        unsafe { (q.from_utf8)(&mut out, at as _, n as c_int) };
    }
    out.0.cast()
}

/// Drop an owned `QString`.
///
/// # Safety
/// `s` is a `QString`'s d-pointer whose reference the caller holds.
pub unsafe fn drop_string(s: *mut c_void) {
    if let Ok(q) = qt() {
        q.release(Shared(s.cast()), 2);
    }
}

/// The items of an owned `QStringList`, which this drops.
///
/// # Safety
/// `l` is a `QStringList`'s d-pointer whose reference the caller holds.
pub unsafe fn owned_list(l: *mut c_void) -> Vec<String> {
    let Ok(q) = qt() else { return Vec::new() };
    let d = l.cast::<ListData>();
    // SAFETY: copying a QStringList can share its array. Only the last list
    // reference also owns the references to the individual strings.
    unsafe {
        if (*d).ref_.load(Relaxed) != 1 {
            let items = borrowed_list((&raw const l).cast());
            q.release_list(d);
            return items;
        }
    }
    (q.list(d).into_iter())
        .map(|s| q.text(Shared(s.cast())))
        .collect()
}

/// # Safety
/// `l` is the d-pointer of an owned QList<int>. Each pointer-wide slot holds an inline int.
pub unsafe fn owned_ints(l: *mut c_void) -> Vec<i32> {
    let Ok(q) = qt() else { return Vec::new() };
    let d = l.cast::<ListData>();
    // SAFETY: read just the initialized four bytes of each slot before releasing the list.
    unsafe {
        let items = ((*d).begin..(*d).end)
            .map(|i| *(*d).array.as_ptr().add(i as usize).cast::<i32>())
            .collect();
        q.release_list(d);
        items
    }
}

pub fn key_upper() -> Result<extern "C" fn(u32) -> u32, String> {
    bind_dyn("Qt5Core.dll", "?toUpper@QChar@@SAII@Z")
}

#[derive(Default, serde::Serialize)]
pub struct ShortcutOverrides {
    bindings: Vec<(String, Vec<u32>)>,
    // Keep the existing bindings wire format. QAction displays only its first
    // shortcut, even when that sequence contains more than one chord.
    shortcut_text: Vec<String>,
}

/// Read Customize Shortcuts' overrides as Studio does (0x7609720). Preserve an empty list:
/// it explicitly clears the constructor shortcut. Called on the Qt main thread.
pub fn shortcut_overrides() -> Result<ShortcutOverrides, String> {
    const GROUP: &str = "Roblox Studio Key Mapping";
    let q = qt()?;
    let core = "Qt5Core.dll";
    let new: unsafe extern "C" fn(*mut [usize; 2], usize) =
        bind_dyn(core, "??0QSettings@@QEAA@PEAVQObject@@@Z")?;
    let begin: unsafe extern "C" fn(*mut [usize; 2], *const c_void) =
        bind_dyn(core, "?beginGroup@QSettings@@QEAAXAEBVQString@@@Z")?;
    let keys: unsafe extern "C" fn(*const [usize; 2], *mut *mut c_void) -> *mut c_void =
        bind_dyn(core, "?childKeys@QSettings@@QEBA?AVQStringList@@XZ")?;
    let free: unsafe extern "C" fn(*mut [usize; 2]) = bind_dyn(core, "??1QSettings@@UEAA@XZ")?;
    // SAFETY: the same QSettings as settings(), restricted to the mapping group.
    let names = with_string(GROUP, |group| unsafe {
        let mut s = [0; 2];
        let mut list = std::ptr::null_mut();
        new(&mut s, 0);
        begin(&mut s, group);
        keys(&s, &mut list);
        free(&mut s);
        owned_list(list)
    })?;
    if names.is_empty() {
        return Ok(ShortcutOverrides::default());
    }
    let paths = names
        .iter()
        .map(|n| format!("{GROUP}/{n}"))
        .collect::<Vec<_>>();
    // SAFETY: main thread, read only. The writer uses QKeySequence::PortableText.
    let values = unsafe { settings(&paths, &[]) }?;
    let gui = "Qt5Gui.dll";
    let parse: unsafe extern "C" fn(*mut *mut ListData, *const c_void, i32) -> *mut *mut ListData =
        bind_dyn(
            gui,
            "?listFromString@QKeySequence@@SA?AV?$QList@VQKeySequence@@@@AEBVQString@@W4SequenceFormat@1@@Z",
        )?;
    let count: unsafe extern "C" fn(&*mut c_void) -> i32 =
        bind_dyn(gui, "?count@QKeySequence@@QEBAHXZ")?;
    let key: unsafe extern "C" fn(&*mut c_void, u32) -> u32 =
        bind_dyn(gui, "??AQKeySequence@@QEBAHI@Z")?;
    let display: unsafe extern "C" fn(&*mut c_void, *mut Shared, i32) -> *mut Shared = bind_dyn(
        gui,
        "?toString@QKeySequence@@QEBA?AVQString@@W4SequenceFormat@1@@Z",
    )?;
    let drop_key: unsafe extern "C" fn(&mut *mut c_void) =
        bind_dyn(gui, "??1QKeySequence@@QEAA@XZ")?;
    // GPUI supplies logical characters. Expand only saved shortcuts with the
    // non-ASCII equivalents from the same QChar table used during recording.
    // Several characters can have the same uppercase key (e.g. both sigmas).
    let upper = key_upper()?;
    let aliases: Vec<_> = (128..=0xffff)
        .filter_map(|ch| {
            let key = upper(ch);
            (key != ch).then_some((key, ch))
        })
        .collect();
    let mut overrides = ShortcutOverrides::default();
    for (name, (_, bytes)) in names.into_iter().zip(values) {
        let mut label = String::new();
        // SAFETY: listFromString creates a fresh list of inline QKeySequence
        // d-pointers. Read NativeText into a QString return slot before release.
        let codes = with_string(&String::from_utf8_lossy(&bytes), |text| unsafe {
            let mut list = std::ptr::null_mut();
            parse(&mut list, text, 1);
            let mut codes = Vec::new();
            for (i, mut sequence) in q.list(list).into_iter().enumerate() {
                if i == 0 {
                    let mut out = Shared(std::ptr::null_mut());
                    display(&sequence, &mut out, 0);
                    label = q.text(out);
                }
                if count(&sequence) == 1 {
                    let code = key(&sequence, 0);
                    codes.push(code);
                    let base = code & 0x01ff_ffff;
                    codes.extend(
                        aliases
                            .iter()
                            .filter_map(|&(key, ch)| (key == base).then_some((code ^ base) | ch)),
                    );
                }
                drop_key(&mut sequence);
            }
            codes
        })?;
        // Studio looks up the encoded key but matches its decoded action name
        // (0x7609866, percent escapes and '+' for space).
        let name = percent_encoding::percent_decode_str(&name.replace('+', " "))
            .decode_utf8_lossy()
            .into_owned();
        overrides.bindings.push((name, codes));
        overrides.shortcut_text.push(label);
    }
    Ok(overrides)
}

/// Find the first `QAction` whose object name is `name` (or the first enabled one when
/// `only_enabled` is set). Returns `(matched_any, chosen)`. Main thread only.
fn find_action(q: &Qt, name: &str, only_enabled: bool) -> (bool, Option<usize>) {
    let needle = q.string(name);
    let mut matched = false;
    let mut check = |a: QObject| -> Option<usize> {
        matched = true;
        // SAFETY: a live QAction found on this thread.
        if !only_enabled || unsafe { (q.action_enabled)(a) } {
            Some(a as usize)
        } else {
            None
        }
    };
    let mut found = empty_list() as *mut ListData;
    // SAFETY: qApp is live on the main thread; qt_qFindChildren_helper filters by objectName.
    unsafe { (q.find_children)(*q.app, &needle, q.action_meta, &mut found, 1) };
    for a in q.list(found) {
        if let Some(hit) = check(a) {
            q.release(needle, 2);
            return (true, Some(hit));
        }
    }
    let mut result = None;
    for w in q.widgets() {
        let mut found = empty_list() as *mut ListData;
        // SAFETY: direct children of a live widget matching `needle`.
        unsafe { (q.find_children)(w, &needle, q.action_meta, &mut found, 0) };
        if let Some(hit) = q.list(found).into_iter().find_map(&mut check) {
            result = Some(hit);
            break;
        }
        let mut list: *mut ListData = std::ptr::null_mut();
        // SAFETY: const member QWidget::actions with a hidden return slot.
        unsafe { (q.widget_actions)(w, &mut list) };
        for a in q.list(list) {
            let mut n = Shared(std::ptr::null_mut());
            // SAFETY: const member QObject::objectName with a hidden return slot.
            unsafe { (q.object_name)(a, &mut n) };
            if q.text(n) == name
                && let Some(hit) = check(a)
            {
                result = Some(hit);
                break;
            }
        }
        if result.is_some() {
            break;
        }
    }
    q.release(needle, 2);
    (matched, result)
}

/// The engine's action whose object name is `name`. Main thread only.
pub fn action(name: &str) -> Option<usize> {
    find_action(qt().ok()?, name, false).1
}

/// # Safety
/// `action` must be a live QAction on the main thread.
pub(crate) unsafe fn enable_action(action: usize) {
    if let Ok(enable) = bind_dyn::<unsafe extern "C-unwind" fn(usize, bool)>(
        "Qt5Widgets.dll",
        "?setEnabled@QAction@@QEAAX_N@Z",
    ) {
        unsafe { enable(action, true) };
    }
}

/// `QListData::shared_null`, the data of every empty QList.
pub(crate) fn empty_list() -> *mut ArrayData {
    static NULL: OnceLock<usize> = OnceLock::new();
    *NULL.get_or_init(|| {
        export("Qt5Core.dll", "?shared_null@QListData@@2UData@1@B").map_or(0, |p| p as usize)
    }) as *mut ArrayData
}

/// A `QList` of the one large `item`, which Qt never frees.
pub(crate) fn static_list<T>(item: &T) -> ListData {
    ListData {
        ref_: AtomicI32::new(-1),
        alloc: 1,
        begin: 0,
        end: 1,
        array: [(item as *const T).cast_mut().cast()],
    }
}

/// Trigger the engine's action whose object name is `name`. Main thread only.
pub fn trigger(name: &str) -> Result<(), String> {
    let q = qt()?;
    let (_, Some(action)) = find_action(q, name, false) else {
        return Err(format!("the engine has no action named {name}"));
    };
    // SAFETY: a live QAction found on this thread.
    if !unsafe { (q.action_enabled)(action as QObject) } {
        return Err(format!("the engine's {name} is disabled right now"));
    }
    line(format_args!("qt: trigger {name}"));
    // SAFETY: as above; QAction::ActionEvent::Trigger is 0.
    unsafe { (q.action_activate)(action as QObject, 0) };
    Ok(())
}

/// `trigger` for an action that Studio hides, which Qt never enables. It is shown for just that moment.
pub fn trigger_hidden(name: &str) -> Result<(), String> {
    type Set = unsafe extern "C-unwind" fn(usize, bool);
    let action = action(name).ok_or_else(|| format!("the engine has no action named {name}"))?;
    let set = |method| bind_dyn::<Set>("Qt5Widgets.dll", method);
    let show = set("?setVisible@QAction@@QEAAX_N@Z")?;
    let enable = set("?setEnabled@QAction@@QEAAX_N@Z")?;
    // SAFETY: a live QAction of this thread, which belongs to Studio's main window.
    unsafe {
        show(action, true);
        enable(action, true);
        let done = trigger(name);
        enable(action, false);
        show(action, false);
        done
    }
}

/// Whether this is the server or a client of a test. It has Studio's actions, but no plugin.
pub fn test_process() -> bool {
    crate::LAUNCH.get().is_some_and(|l| l.role.is_some())
}

/// The engine's action for `uri` in the process of a test.
pub fn native(uri: &str) -> Option<&'static str> {
    let &(_, name) = (renium_ipc::NATIVE_ACTIONS.iter()).find(|n| n.0 == uri)?;
    test_process().then_some(name)
}

/// The Explorer's menu in the process of a test: Studio's own actions and what the shell does
/// itself. Main thread only.
pub fn native_menu(uris: &[String]) -> Vec<renium_ipc::ExplorerMenuItem> {
    const SHELL: [&str; 4] = [
        "BuilderTools/InsertPartIntoSelection",
        "Explorer/CollapseAll",
        "Explorer/ExpandAll",
        "Explorer/Rename",
    ];
    let item = |uri: &String| {
        let action = native(uri).and_then(|name| find_action(qt().ok()?, name, true).1);
        (action.is_some() || SHELL.contains(&uri.as_str())).then(|| renium_ipc::ExplorerMenuItem {
            action: uri.clone(),
            text: String::new(),
            shortcut: (action.and_then(|a| action_shortcut(a).ok())).unwrap_or_default(),
            enabled: true,
            checked: false,
        })
    };
    uris.iter().filter_map(item).collect()
}

/// Whether the engine has the action `name` and it is enabled. Main thread only.
pub fn enabled(name: &str) -> bool {
    qt().is_ok_and(|q| find_action(q, name, true).1.is_some())
}

/// The class and object name of the native widget `hwnd`. Main thread only.
pub fn widget(hwnd: usize) -> Result<Option<(String, String)>, String> {
    let q = qt()?;
    // SAFETY: static QWidget::find; null for windows that are not native widgets.
    let w = unsafe { (q.widget_find)(hwnd) };
    if w.is_null() {
        return Ok(None);
    }
    Ok(Some((class_name(w as usize)?, object_name(w as usize)?)))
}

/// `obj`'s objectName. Thread of `obj`.
pub fn object_name(obj: usize) -> Result<String, String> {
    let q = qt()?;
    Ok(q.string_member(obj as QObject, q.object_name))
}

/// An action, the enabled state awaited, and what to call once it is reached.
type Watch = (Tracked, bool, Box<dyn FnOnce() + Send>);
static WATCH: std::sync::Mutex<Option<Watch>> = std::sync::Mutex::new(None);
/// The one wait of `once_enabled`, which a test or a close that starts meanwhile leaves alone.
static AFTER: std::sync::Mutex<Option<Watch>> = std::sync::Mutex::new(None);

/// Call `then` once the engine's action `name` becomes `enabled`, as the engine reports
/// through `QEvent::ActionChanged` to the widgets showing it. Main thread only.
pub fn when(name: &str, enabled: bool, then: fn()) -> Result<(), String> {
    let action = find_action(qt()?, name, false)
        .1
        .ok_or_else(|| format!("the engine has no action named {name}"))?;
    *WATCH.lock().unwrap() = Some((track(action)?, enabled, Box::new(then)));
    Ok(())
}

/// Call `then` now if the engine's action `name` is enabled, else once it is, or after two seconds:
/// the place may be gone by then. Main thread only.
pub fn once_enabled(name: &str, then: impl FnOnce() + Send + 'static) {
    let action = qt().ok().and_then(|q| find_action(q, name, false).1);
    match action.filter(|_| !enabled(name)).map(track) {
        Some(Ok(action)) => {
            *AFTER.lock().unwrap() = Some((action, true, Box::new(then)));
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_secs(2));
                let late = AFTER.lock().unwrap().take();
                if let Some((_, _, then)) = late {
                    then();
                }
            });
        }
        _ => then(),
    }
}

/// Drop a wait for `enabled` that has not been met; whether there was one.
pub fn unmet(enabled: bool) -> bool {
    let mut watch = WATCH.lock().unwrap();
    watch.take_if(|w| w.1 == enabled).is_some()
}

/// Whether a wait for `enabled` has not been met yet.
pub fn awaits(enabled: bool) -> bool {
    WATCH
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|w| w.1 == enabled)
}

/// The bridge's event filter: `(watched, event type) -> consume`.
pub type Filter = fn(usize, u16) -> bool;
static FILTER: OnceLock<Filter> = OnceLock::new();
static HIDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// QObject's virtuals: metaObject, qt_metacast, qt_metacall, destructor, event, eventFilter,
/// timerEvent, childEvent, customEvent, connectNotify, disconnectNotify.
const QOBJECT_VIRTUALS: usize = 11;
const EVENT_FILTER: usize = 5;

unsafe extern "C-unwind" fn event_filter(
    _: QObject,
    watched: QObject,
    event: *const c_void,
) -> bool {
    let _ours = crate::trace::Ours;
    // QEvent: vptr, d, then `ushort t`.
    let kind = unsafe { *((event as *const u8).add(16) as *const u16) };
    if kind == 9 && HIDING.load(Relaxed) {
        return true;
    }
    // QEvent::HideToParent, which every QWidget::setVisible(false) sends, native window or not.
    if kind == 27 {
        crate::input_config::hidden(watched as usize);
        crate::merge::hidden(watched as usize);
    }
    if matches!(kind, 17 | 18 | 76)
        && let Err(e) = crate::message_box::connection_event(watched as usize, kind)
    {
        crate::trace::line(format_args!("connection indicator: {e}"));
    }
    // QEvent::ActionChanged is a QActionEvent: QEvent (24 bytes), then the action.
    if kind == 113 {
        let action = unsafe { *((event as *const u8).add(24) as *const QObject) };
        for watch in [&WATCH, &AFTER] {
            let met = watch.lock().unwrap().take_if(|(a, enabled, _)| {
                a.is(action as usize)
                    && unsafe { (qt().unwrap().action_enabled)(action) } == *enabled
            });
            if let Some((_, _, then)) = met {
                then();
            }
        }
    }
    FILTER.get().is_some_and(|f| f(watched as usize, kind))
}

/// The bridge's filter object, created on the main thread at first use.
fn filter_object(q: &Qt) -> QObject {
    static OBJECT: OnceLock<usize> = OnceLock::new();
    *OBJECT.get_or_init(|| unsafe {
        // QObject is a vtable pointer and a d-pointer; it lives as long as the process.
        let object = (q.malloc)(16) as QObject;
        (q.object_new)(object, std::ptr::null_mut());
        let genuine = *(object as *const *const usize);
        let mut table = Box::new([0usize; QOBJECT_VIRTUALS]);
        for (i, e) in table.iter_mut().enumerate() {
            *e = *genuine.add(i);
        }
        table[EVENT_FILTER] = event_filter as *const () as usize;
        *(object as *mut *const usize) = Box::leak(table).as_ptr();
        object as usize
    }) as QObject
}

/// Filter every event the main thread delivers through `filter`. Main thread only.
pub fn install_app_filter(filter: Filter) -> Result<(), String> {
    let q = qt()?;
    if FILTER.set(filter).is_err() {
        return Ok(());
    }
    // SAFETY: qApp and the filter object live on this thread.
    unsafe { (q.install_filter)(*q.app, filter_object(q)) };
    Ok(())
}

/// `QtPrivate::QSlotObjectBase` calling `call(sender)` at each emission of a signal.
#[repr(C)]
struct Hook {
    ref_: AtomicI32,
    impl_: unsafe extern "C-unwind" fn(c_int, *mut Hook, QObject, *mut *mut c_void, *mut bool),
    call: fn(usize),
    sender: usize,
}

unsafe extern "C-unwind" fn hook_impl(
    which: c_int,
    this: *mut Hook,
    _: QObject,
    _: *mut *mut c_void,
    _: *mut bool,
) {
    let _ours = crate::trace::Ours;
    match which {
        0 => drop(unsafe { Box::from_raw(this) }),
        1 => unsafe { ((*this).call)((*this).sender) },
        _ => {}
    }
}

/// Call `call(sender)` directly at each emission of `sender`'s `signal`, exported by `module`
/// with the staticMetaObject `meta` of its class, as a functor connection made by
/// `QObject::connect` does, until `sender` or qApp goes. Main thread.
pub fn connect(
    sender: usize,
    module: &str,
    signal: &str,
    meta: &str,
    call: fn(usize),
) -> Result<(), String> {
    let q = qt()?;
    #[allow(clippy::type_complexity)]
    let connect: unsafe extern "C" fn(
        *mut usize,
        QObject,
        *const [usize; 2],
        QObject,
        *mut c_void,
        *mut Hook,
        c_int,
        *const c_int,
        *const c_void,
    ) -> *mut usize = bind_dyn("Qt5Core.dll", CONNECT)?;
    let release: unsafe extern "C" fn(*mut usize) =
        bind_dyn("Qt5Core.dll", "??1Connection@QMetaObject@@QEAA@XZ")?;
    // The signal as a pointer to member: its address, then a zero this-adjustment.
    let pmf = [export(module, signal)? as usize, 0];
    let meta = export(module, meta)?;
    let hook = Box::into_raw(Box::new(Hook {
        ref_: AtomicI32::new(1),
        impl_: hook_impl,
        call,
        sender,
    }));
    let mut connection = 0;
    // SAFETY: live objects on their thread; Qt owns the hook from here (DirectConnection).
    unsafe {
        connect(
            &mut connection,
            sender as QObject,
            &pmf,
            *q.app,
            std::ptr::null_mut(),
            hook,
            1,
            std::ptr::null(),
            meta,
        );
        let made = connection != 0;
        release(&mut connection);
        if made {
            Ok(())
        } else {
            Err(format!("QObject::connect refused {signal}"))
        }
    }
}

/// Send the signal `name` of the program itself with `value`. Main thread.
pub fn emit(name: &str, value: c_int) -> Result<(), String> {
    let signal: unsafe extern "C" fn(QObject, c_int) = bind_dyn("Qt5Gui.dll", name)?;
    // SAFETY: a signal of QGuiApplication with one enum.
    unsafe { signal(*qt()?.app, value) };
    Ok(())
}

/// Post a plain `QEvent(kind)` to `receiver`, as the engine does to request a frame.
fn post(receiver: usize, kind: u16) -> Result<(), String> {
    let q = qt()?;
    // SAFETY: QEvent is 24 bytes; Qt deletes posted events after delivery.
    unsafe {
        let event = (q.malloc)(24);
        if event.is_null() {
            return Err("out of memory".into());
        }
        (q.event_new)(event, c_int::from(kind));
        (q.post_event)(receiver as QObject, event, 0);
    }
    Ok(())
}

/// `QPointer`'s tracking of `object`: Qt zeroes the shared count's `strongref` (+4, -1 while
/// the object lives) when it is destroyed. Taken on the main thread while the object lives.
pub struct Tracked {
    object: usize,
    refs: *const [AtomicI32; 2],
}

// SAFETY: the shared count is atomic; the object is only posted to on the main thread.
unsafe impl Send for Tracked {}

pub fn track(object: usize) -> Result<Tracked, String> {
    let q = qt()?;
    if object == 0 {
        return Err("null Qt object".into());
    }
    // SAFETY: a live QObject; the call takes a weak reference on its shared count.
    let refs = unsafe { (q.get_and_ref)(object as QObject) };
    if refs.is_null() {
        return Err("Qt object was destroyed".into());
    }
    Ok(Tracked { object, refs })
}

impl Tracked {
    /// The object, while it lives. Main thread.
    pub fn live(&self) -> Option<usize> {
        self.is(self.object).then_some(self.object)
    }

    /// Tracks `object`, which still lives. Main thread.
    pub fn is(&self, object: usize) -> bool {
        // SAFETY: the shared count outlives this weak reference.
        self.object == object && unsafe { (*self.refs)[1].load(Acquire) } != 0
    }

    /// Post a `kind` event to the object if it still lives. Main thread.
    pub fn post(&self, kind: u16) -> Result<bool, String> {
        let lives = self.is(self.object);
        if lives {
            post(self.object, kind)?;
        }
        Ok(lives)
    }
}

impl Drop for Tracked {
    fn drop(&mut self) {
        // SAFETY: the weak reference `track` took; the last one frees the count, as Qt does.
        unsafe {
            if (*self.refs)[0].fetch_sub(1, AcqRel) == 1
                && let Ok(q) = qt()
            {
                (q.free)(self.refs.cast());
            }
        }
    }
}

/// The size Studio fixed on the widget, if its layout has no say. Main thread.
pub fn fixed_size(hwnd: usize) -> Option<[u32; 2]> {
    let q = qt().ok()?;
    // SAFETY: QWidget::find gives us a live widget or null. Both const members return a QSize.
    unsafe {
        let w = (q.widget_find)(hwnd);
        if w.is_null() {
            return None;
        }
        let (mut min, mut max) = ([0; 2], [0; 2]);
        (q.minimum_size)(w, &mut min);
        (q.maximum_size)(w, &mut max);
        (min == max).then_some(min)
    }
}

/// Fix the native widget `hwnd` at `width` x `height`; its layouts make room. Main thread.
pub fn set_fixed_size(hwnd: usize, width: u32, height: u32) -> Result<(), String> {
    let q = qt()?;
    // SAFETY: static QWidget::find.
    let w = unsafe { (q.widget_find)(hwnd) };
    if w.is_null() {
        return Err(format!("window {hwnd:#x} is not a native widget"));
    }
    // SAFETY: a live widget on this thread.
    unsafe { (q.set_fixed_size)(w, width as c_int, height as c_int) };
    Ok(())
}

/// What the dock panel `panel` holds asks for no room in the engine's window. That one may be as
/// small as 1280 pixels, and a new panel that gets none there counts as closed: its relay hears
/// no show event (0x87c8d30) and switches the gui off. Main thread.
pub fn no_minimum(panel: usize) -> Result<(), String> {
    let layout: unsafe extern "C" fn(usize) -> usize =
        bind_dyn("Qt5Widgets.dll", "?layout@QWidget@@QEBAPEAVQLayout@@XZ")?;
    let constraint: unsafe extern "C" fn(usize, c_int) = bind_dyn(
        "Qt5Widgets.dll",
        "?setSizeConstraint@QLayout@@QEAAXW4SizeConstraint@1@@Z",
    )?;
    let minimum: unsafe extern "C" fn(usize, c_int, c_int) =
        bind_dyn("Qt5Widgets.dll", "?setMinimumSize@QWidget@@QEAAXHH@Z")?;
    // SAFETY: a live Qtitan panel, which always has a layout. 1 is SetNoConstraint.
    unsafe {
        constraint(layout(panel), 1);
        minimum(panel, 0, 0);
    }
    Ok(())
}

/// The login page stays beside the place and asks for the width its banner last had, the whole
/// window. Main thread.
pub fn shrink_login_page() -> Result<(), String> {
    let Some(window) = main_window() else {
        return Ok(());
    };
    let page = children(window as usize, "QWidget", Some("loginPageDocumentPanel"))?;
    page.into_iter().try_for_each(no_minimum)
}

/// The table of a plugin panel's engine side, `RBX::Studio::QEngineWidget`'s second base, behind
/// QWidget's 48 bytes. Slot 4 is the factor from the widget's size to its gui's
/// (`PluginWidgetRelay::updateGuiWithEngineWidgetSize`, 0x87bea20), slot 5 the device pixel ratio
/// that the gui is drawn with (0x87f2c00). In Studio Qt scales the widget. Ours has the size of
/// its pixels and a ratio of 1.
#[repr(C)]
struct Panel {
    scale: f32,
    genuine: *const usize,
    /// From the locator before slot 0, and past the last one.
    table: [usize; 33],
}
// SAFETY: written before it is shared.
unsafe impl Send for Panel {}
unsafe impl Sync for Panel {}

unsafe extern "C" fn panel_ratio(this: *const *const Panel) -> f32 {
    // SAFETY: only our tables hold this function; the pointer is to their slot 0.
    unsafe { (*(*this).byte_sub(std::mem::offset_of!(Panel, table) + 8)).scale }
}

unsafe extern "C" fn panel_factor(this: *const *const Panel) -> f32 {
    // SAFETY: as above.
    1. / unsafe { panel_ratio(this) }
}

/// Lay out what `hwnd` shows in units of `scale` pixels, from its next size on. Main thread.
pub fn set_scale(hwnd: usize, scale: f32) {
    static PANELS: std::sync::Mutex<Vec<&Panel>> = std::sync::Mutex::new(Vec::new());
    let mut panels = PANELS.lock().unwrap();
    let at = (find(hwnd) + 48) as *mut *const usize;
    // SAFETY: a live QEngineWidget on this thread; its table lies in read-only data.
    unsafe {
        let now = *at;
        let genuine = (panels.iter())
            .find(|p| &raw const p.table[1] == now)
            .map_or(now, |p| p.genuine);
        let known = (panels.iter()).find(|p| p.genuine == genuine && p.scale == scale);
        let p = known.copied().unwrap_or_else(|| {
            let mut table: [usize; 33] = genuine.sub(1).cast::<[usize; 33]>().read();
            table[1 + 4] = panel_factor as *const () as usize;
            table[1 + 5] = panel_ratio as *const () as usize;
            let p = Box::leak(Box::new(Panel {
                scale,
                genuine,
                table,
            }));
            panels.push(p);
            p
        });
        *at = &p.table[1];
    }
}

/// The device pixel ratio of the native widget `hwnd`'s window. Main thread only.
pub fn device_pixel_ratio(hwnd: usize) -> Result<f64, String> {
    let q = qt()?;
    let handle: unsafe extern "C" fn(QObject) -> QObject = bind_dyn(
        "Qt5Widgets.dll",
        "?windowHandle@QWidget@@QEBAPEAVQWindow@@XZ",
    )?;
    let ratio: unsafe extern "C" fn(QObject) -> f64 =
        bind_dyn("Qt5Gui.dll", "?devicePixelRatio@QWindow@@QEBANXZ")?;
    // SAFETY: static QWidget::find, then const members of live objects.
    unsafe {
        let w = (q.widget_find)(hwnd);
        if w.is_null() {
            return Err(format!("window {hwnd:#x} is not a native widget"));
        }
        let window = handle(w);
        if window.is_null() {
            return Err(format!("widget of {hwnd:#x} has no QWindow"));
        }
        Ok(ratio(window))
    }
}

pub fn bind_dyn<T: Copy>(module: &str, name: &str) -> Result<T, String> {
    let p = export(module, name)?;
    // SAFETY: caller names the export's exact signature.
    Ok(unsafe { std::mem::transmute_copy(&p) })
}

/// How many millimetres `pixels` are on the screen, as Qt tells it of a widget of that size.
pub fn millimetres(pixels: u32) -> u32 {
    static EACH: OnceLock<f64> = OnceLock::new();
    let each = EACH.get_or_init(|| {
        let of = |name: &str| -> Result<f64, String> {
            let screen: unsafe extern "C" fn() -> usize = bind_dyn(
                "Qt5Gui.dll",
                "?primaryScreen@QGuiApplication@@SAPEAVQScreen@@XZ",
            )?;
            let get: unsafe extern "C" fn(usize) -> f64 = bind_dyn("Qt5Gui.dll", name)?;
            // SAFETY: getters of a screen, which Qt keeps for as long as the engine runs.
            match unsafe { screen() } {
                0 => Err("no screen".into()),
                screen => Ok(unsafe { get(screen) }),
            }
        };
        let dots = of("?physicalDotsPerInch@QScreen@@QEBANXZ");
        let ratio = of("?devicePixelRatio@QScreen@@QEBANXZ");
        line(format_args!(
            "millimetres: {dots:?} dots per inch, {ratio:?} pixels each"
        ));
        25.4 / dots.map_or(96.0, |dots| dots * ratio.unwrap_or(1.0))
    });
    (f64::from(pixels) * each).round() as u32
}

// ---------------------------------------------------------------------------------------
// High-DPI scaling.

const SET_ROUNDING_POLICY: &str = "?setHighDpiScaleFactorRoundingPolicy@QGuiApplication@@SAXW4HighDpiScaleFactorRoundingPolicy@Qt@@@Z";
/// `Qt::AA_DisableHighDpiScaling`.
const AA_DISABLE_HIGH_DPI_SCALING: c_int = 21;
static ROUNDING_POLICY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Redirect the host's call that configures high-DPI scaling. The engine makes it on the
/// main thread before it constructs the application, which is when Qt accepts the
/// attribute that vetoes scaling: widgets are then laid out in device pixels, so a frame
/// request's size is the viewport's size on every monitor.
///
/// # Safety
/// `module` is a mapped image with bound imports.
pub unsafe fn consider(module: *const u8, path: &str) {
    let lower = path.to_ascii_lowercase();
    let is_host = crate::is_host_path(path);
    if lower.ends_with("\\qt5core.dll") || is_host {
        for (symbol, hook, genuine) in [
            (
                "timeSetEvent",
                time_set_event as *const () as usize,
                &TIME_SET_EVENT,
            ),
            (
                "timeKillEvent",
                time_kill_event as *const () as usize,
                &TIME_KILL_EVENT,
            ),
        ] {
            // SAFETY: caller contract; the hooks match winmm's signatures.
            match unsafe { crate::iat::redirect(module, "winmm.dll", symbol, hook) } {
                Ok(crate::iat::Redirect::Done(g)) => genuine.store(g, Relaxed),
                Ok(crate::iat::Redirect::Absent) => line(format_args!(
                    "qt: {path} does not import winmm.dll!{symbol}"
                )),
                Err(e) => crate::trace::fault(crate::fault::IMPORT, &format!("{path}: {e}")),
            }
        }
    }
    if Speed::D3d9.on()
        && (is_host || lower.ends_with("\\qwindows.dll") || lower.ends_with("\\qt5core.dll"))
    {
        for (symbol, hook, genuine) in [
            (
                "LoadLibraryA",
                load_library_a as *const () as usize,
                &LOAD_LIBRARY[0],
            ),
            (
                "LoadLibraryW",
                load_library_w as *const () as usize,
                &LOAD_LIBRARY[1],
            ),
        ] {
            // SAFETY: caller contract; the hooks match kernel32's signatures.
            if let Ok(crate::iat::Redirect::Done(g)) =
                unsafe { crate::iat::redirect(module, "kernel32.dll", symbol, hook) }
                && g != hook
            {
                genuine.store(g, Relaxed);
            }
        }
    }
    if lower.ends_with("\\qtitandocking.dll") {
        // SAFETY: caller contract.
        unsafe { script_tabs::consider(module, path) };
    }
    if !is_host {
        return;
    }
    if Speed::PlainCwd.on() {
        normalize_cwd();
    }
    for (dll, symbol, hook, genuine) in [
        (
            "Qt5Gui.dll",
            SET_ROUNDING_POLICY,
            rounding_policy as *const () as usize,
            &ROUNDING_POLICY,
        ),
        (
            "Qt5Core.dll",
            LOCK_NEW,
            lock_new as *const () as usize,
            &LOCK_GENUINE[0],
        ),
        (
            "Qt5Core.dll",
            LOCK_DROP,
            lock_drop as *const () as usize,
            &LOCK_GENUINE[1],
        ),
        (
            "Qt5Core.dll",
            LOCK_TRY,
            lock_try as *const () as usize,
            &LOCK_GENUINE[2],
        ),
        (
            "Qt5Widgets.dll",
            ACTIVATE,
            action_activated as *const () as usize,
            &ACTIVATE_GENUINE,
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
    for (symbol, hook, slot) in [
        (
            "?activate@QMetaObject@@SAXPEAVQObject@@PEBU1@HPEAPEAX@Z",
            meta_activate as *const () as usize,
            &META_GENUINE[0],
        ),
        (
            "?invokeMethodImpl@QMetaObject@@CA_NPEAVQObject@@PEAVQSlotObjectBase@QtPrivate@@W4ConnectionType@Qt@@PEAX@Z",
            meta_invoke as *const () as usize,
            &META_GENUINE[1],
        ),
    ] {
        if let Ok(crate::iat::Redirect::Done(g)) =
            unsafe { crate::iat::redirect(module, "Qt5Core.dll", symbol, hook) }
            && g != hook
        {
            slot.store(g, Relaxed);
        }
    }
    for (enabled, dll, symbol, hook, slot) in [
        (
            crate::headless::no_shell() && Speed::ChildWindows.on(),
            "Qt5Widgets.dll",
            "?winId@QWidget@@QEBA_KXZ",
            window_id as *const () as usize,
            &WINDOW_ID,
        ),
        (
            Speed::StartImages.on(),
            "Qt5Gui.dll",
            "??0QImage@@QEAA@AEBVQString@@PEBD@Z",
            qimage_from_path as *const () as usize,
            &QIMAGE_FROM_PATH,
        ),
        (
            crate::headless::no_shell() && Speed::DeviceFrames.on(),
            "Qt5Gui.dll",
            "?load@QImage@@QEAA_NAEBVQString@@PEBD@Z",
            qimage_load as *const () as usize,
            &QIMAGE_LOAD,
        ),
        (
            crate::headless::no_shell() && Speed::StartImages.on(),
            "Qt5Gui.dll",
            "?start@QMovie@@QEAAXXZ",
            qmovie_start as *const () as usize,
            &QMOVIE_START,
        ),
        (
            crate::headless::no_shell() && test_process() && Speed::PlayerStyles.on(),
            "Qt5Widgets.dll",
            "?setStyleSheet@QWidget@@QEAAXAEBVQString@@@Z",
            widget_style as *const () as usize,
            &WIDGET_STYLE,
        ),
    ] {
        if enabled
            && let Ok(crate::iat::Redirect::Done(g)) =
                unsafe { crate::iat::redirect(module, dll, symbol, hook) }
            && g != hook
        {
            slot.store(g, Relaxed);
        }
    }
}

static WINDOW_ID: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

unsafe extern "C-unwind" fn window_id(widget: usize) -> usize {
    let _ours = crate::trace::Ours;
    if inherits(widget, c"RBX::Studio::QEngineWidget")
        && let Ok(set) = bind_dyn::<unsafe extern "C" fn(usize, i32, bool)>(
            "Qt5Widgets.dll",
            "?setAttribute@QWidget@@QEAAXW4WidgetAttribute@Qt@@_N@Z",
        )
    {
        // SAFETY: QWidget::setAttribute on this view. With Qt::WA_DontCreateNativeAncestors,
        // winId below creates a handle for the view and leaves its parents alone.
        unsafe { set(widget, 101, true) };
    }
    // SAFETY: the original QWidget::winId on its widget.
    let get: unsafe extern "C-unwind" fn(usize) -> usize =
        unsafe { std::mem::transmute(WINDOW_ID.load(Relaxed)) };
    unsafe { get(widget) }
}

const ACTIVATE: &str = "?activate@QAction@@QEAAXW4ActionEvent@1@@Z";
static ACTIVATE_GENUINE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

unsafe extern "C-unwind" fn action_activated(action: usize, event: c_int) {
    let _ours = crate::trace::Ours;
    if !crate::plugins::pick_tool(action) {
        // SAFETY: the export this hook stands for, with its own arguments.
        unsafe {
            let genuine: unsafe extern "C-unwind" fn(usize, c_int) =
                std::mem::transmute(ACTIVATE_GENUINE.load(Relaxed));
            genuine(action, event)
        }
    }
}

static QIMAGE_FROM_PATH: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static QIMAGE_LOAD: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static QMOVIE_START: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static WIDGET_STYLE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

unsafe fn image_path(path: Option<&Shared>) -> &[u16] {
    let Some(&Shared(d)) = path else {
        return &[];
    };
    // SAFETY: Qt lends the QString for this call, including its UTF-16 data.
    unsafe {
        if d.is_null() || (*d).size <= 0 {
            return &[];
        }
        let ptr = (d as usize).wrapping_add_signed((*d).offset);
        std::slice::from_raw_parts(ptr as *const u16, (*d).size as usize)
    }
}

fn image_under(path: &[u16], prefix: &str) -> bool {
    let mut units = path.iter();
    prefix.encode_utf16().all(|c| units.next() == Some(&c))
}

fn device_frame(path: &[u16]) -> bool {
    image_under(path, ":/images/DeviceWireframes/")
        || image_under(path, ":/images/KeyboardWireframes/")
}

// Studio caches the decoded artwork for every device ever selected. Only the hidden
// Qt labels use it. Device settings, insets and the game's own viewport are separate.
unsafe extern "C" fn qimage_load(
    this: *mut c_void,
    path: *const Shared,
    fmt: *const c_char,
) -> bool {
    if device_frame(unsafe { image_path(path.as_ref()) }) {
        return false;
    }
    // SAFETY: the original QImage::load with its own arguments.
    let load: unsafe extern "C" fn(*mut c_void, *const Shared, *const c_char) -> bool =
        unsafe { std::mem::transmute(QIMAGE_LOAD.load(Relaxed)) };
    unsafe { load(this, path, fmt) }
}

// Studio's animated pictures say that something loads. The one of the start page never stops, and
// without a window it only takes the main thread's time.
unsafe extern "C" fn qmovie_start(_: *mut c_void) {}

/// The server and players each build Studio's command bar. Keep its document and
/// controls, but let hidden Qt widgets inherit the application style. Roblox draws the game.
unsafe extern "C" fn widget_style(_: QObject, _: *const Shared) {}

unsafe extern "C" fn qimage_from_path(
    this: *mut c_void,
    path: *const Shared,
    fmt: *const c_char,
) -> *mut c_void {
    if image_under(unsafe { image_path(path.as_ref()) }, ":/images/StartPage/") {
        static QIMAGE_NULL: OnceLock<Option<unsafe extern "C" fn(*mut c_void) -> *mut c_void>> =
            OnceLock::new();
        if let Some(ctor) =
            *QIMAGE_NULL.get_or_init(|| bind_dyn("Qt5Gui.dll", "??0QImage@@QEAA@XZ").ok())
        {
            return unsafe { ctor(this) };
        }
    }
    let genuine: unsafe extern "C" fn(*mut c_void, *const Shared, *const c_char) -> *mut c_void =
        unsafe { std::mem::transmute(QIMAGE_FROM_PATH.load(Relaxed)) };
    unsafe { genuine(this, path, fmt) }
}

static META_GENUINE: [std::sync::atomic::AtomicUsize; 2] =
    [const { std::sync::atomic::AtomicUsize::new(0) }; 2];

/// A cloud place can be usable before the background loader even starts. Closing
/// then destroys its controller while the loader still writes to it.
pub(crate) static LOADING_UNIVERSE: AtomicBool = AtomicBool::new(false);

fn hidden_output_kind(meta: *const c_void) -> u8 {
    let key = meta as usize;
    if key == 0 {
        return 0;
    }
    thread_local! {
        static LAST: std::cell::Cell<(usize, u8)> = const { std::cell::Cell::new((0, 0)) };
        static CACHE: std::cell::RefCell<std::collections::HashMap<usize, u8>> = Default::default();
    }
    let last = LAST.get();
    if last.0 == key {
        return last.1;
    }
    let kind = CACHE.with(|c| {
        *c.borrow_mut().entry(key).or_insert_with(|| {
            static CLASS: OnceLock<Option<unsafe extern "C" fn(*const c_void) -> *const c_char>> =
                OnceLock::new();
            CLASS
                .get_or_init(|| bind_dyn("Qt5Core.dll", "?className@QMetaObject@@QEBAPEBDXZ").ok())
                .map_or(0, |f| {
                    let p = unsafe { f(meta) };
                    if p.is_null() {
                        return 0;
                    }
                    match unsafe { std::ffi::CStr::from_ptr(p) }.to_bytes() {
                        b"SystemOutputModel" => 2,
                        b"IStudioStandardOut"
                        | b"StudioStandardOut"
                        | b"OutputBatchEventController"
                        | b"SystemOutputController"
                        | b"SystemOutputLogView"
                        | b"RobloxTextOutputWidget" => 1,
                        b"RBX::Studio::LoginController" => 3,
                        b"RBX::Studio::UserContextController" => 4,
                        b"RBX::Studio::IPlaceManager" => 5,
                        _ => 0,
                    }
                })
        })
    });
    LAST.set((key, kind));
    kind
}

/// `hidden_output_kind` of a live object, or none for one that is gone. At closing Studio can
/// still ask for a call on an object of the place it has just closed. The first word of a freed
/// block leads to the next one, so no module has it as a table of functions. One that is used again
/// can have the table of another class, whose first function may be its destructor.
unsafe fn receiver_kind(obj: QObject) -> Option<u8> {
    thread_local! {
        static KINDS: std::cell::RefCell<std::collections::HashMap<usize, u8>> = Default::default();
    }
    // SAFETY: `reads_on` gets it past an object whose memory is gone too.
    let table = unsafe { word(obj as usize) };
    if let Some(kind) = KINDS.with_borrow(|kinds| kinds.get(&table).copied()) {
        return Some(kind);
    }
    if !crate::d3d::in_module(table) || !names_itself(obj as usize) {
        return None;
    }
    // SAFETY: a live object's first function is `metaObject`.
    let meta = unsafe {
        std::mem::transmute::<usize, unsafe extern "C" fn(QObject) -> *const c_void>(
            *(table as *const usize),
        )(obj)
    };
    let kind = hidden_output_kind(meta);
    KINDS.with_borrow_mut(|kinds| kinds.insert(table, kind));
    Some(kind)
}

/// The word at this address, or 0 where nothing can be read once Studio has its window. We give
/// freed memory back much sooner than Studio alone does.
#[unsafe(naked)]
unsafe extern "C" fn word(at: usize) -> usize {
    std::arch::naked_asm!("mov rax, [rcx]", "ret")
}

/// Whether an exception came from `word`, which then goes on with a zero.
pub fn reads_on(at: &mut CONTEXT) -> bool {
    static ZERO: usize = 0;
    let ours = at.Rip == word as *const () as u64;
    if ours {
        at.Rcx = &raw const ZERO as u64;
    }
    ours
}

/// Whether the second word leads to a `QObjectData`, which has the address of its object behind its
/// own table.
fn names_itself(obj: usize) -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let word = |at: usize| {
        let (mut word, null) = (0usize, std::ptr::null_mut());
        // SAFETY: fails where nothing can be read.
        let read = unsafe {
            ReadProcessMemory(
                GetCurrentProcess(),
                at as _,
                (&raw mut word).cast(),
                8,
                null,
            )
        };
        (read != 0).then_some(word)
    };
    word(obj + 8).and_then(|data| word(data.wrapping_add(8))) == Some(obj)
}

unsafe extern "C-unwind" fn meta_invoke(
    obj: QObject,
    slot: *mut SlotObject,
    ty: c_int,
    ret: *mut c_void,
) -> bool {
    let _ours = crate::trace::Ours;
    if !obj.is_null() && ret.is_null() && !slot.is_null() {
        let kind = unsafe { receiver_kind(obj) };
        if kind.is_none() {
            crate::trace::line(format_args!(
                "qt: a call for an object that is gone, left out"
            ));
        }
        // Qt too drops the calls that wait for an object when it goes.
        if matches!(kind, None | Some(1 | 2)) {
            if unsafe { (*slot).ref_.fetch_sub(1, AcqRel) == 1 } {
                unsafe {
                    ((*slot).impl_)(
                        0,
                        slot,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                    )
                };
            }
            return true;
        }
    }
    let f: unsafe extern "C-unwind" fn(QObject, *mut SlotObject, c_int, *mut c_void) -> bool =
        unsafe { std::mem::transmute(META_GENUINE[1].load(Relaxed)) };
    unsafe { f(obj, slot, ty, ret) }
}

static DISCONNECTED_MODELS: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());

unsafe fn disconnect_output_model(model: QObject, expected_meta: *const c_void) {
    if model.is_null() || !Speed::HiddenOutput.on() {
        return;
    }
    let addr = model as usize;
    {
        let mut seen = DISCONNECTED_MODELS.lock().unwrap();
        if seen.contains(&addr) {
            return;
        }
        seen.push(addr);
    }
    let vtable = unsafe { *(model as *const *const usize) };
    if vtable.is_null() {
        return;
    }
    let meta_fn: unsafe extern "C" fn(QObject) -> *const c_void =
        unsafe { std::mem::transmute(*vtable) };
    if unsafe { meta_fn(model) } != expected_meta {
        return;
    }
    let dtor_thunk = unsafe { *vtable.add(3) } as *const u8;
    if dtor_thunk.is_null() {
        return;
    }
    let thunk = unsafe { std::slice::from_raw_parts(dtor_thunk, 32) };
    let Some(call_pos) = thunk.iter().position(|&b| b == 0xE8) else {
        return;
    };
    if call_pos + 12 > thunk.len()
        || !thunk[call_pos + 5..call_pos + 12]
            .windows(3)
            .any(|w| w == [0xF6, 0xC3, 0x01])
    {
        return;
    }
    let rel = i32::from_le_bytes(thunk[call_pos + 1..call_pos + 5].try_into().unwrap());
    let inner = unsafe { dtor_thunk.add(call_pos + 5).offset(rel as isize) };
    let code = unsafe { std::slice::from_raw_parts(inner, 0x600) };
    let mut found: Vec<(i32, *const u8)> = Vec::new();
    let mut i = 0;
    while i + 19 <= code.len() {
        let rex = code[i];
        if (rex == 0x48 || rex == 0x49)
            && code[i + 1] == 0x8D
            && (code[i + 2] & 0xF8) == 0x88
            && code[i + 7] == 0xE8
            && code[i + 12] == rex
            && code[i + 13] == 0x8B
            && code[i + 14] == code[i + 2]
            && code[i + 3..i + 7] == code[i + 15..i + 19]
        {
            let tail = &code[i + 19..(i + 43).min(code.len())];
            if tail.windows(5).any(|w| w == [0xF0, 0x0F, 0xC1, 0x41, 0x04]) {
                let disp = i32::from_le_bytes(code[i + 3..i + 7].try_into().unwrap());
                let call_rel = i32::from_le_bytes(code[i + 8..i + 12].try_into().unwrap());
                let target = unsafe { inner.add(i + 12).offset(call_rel as isize) };
                found.push((disp, target));
                i += 19;
                continue;
            }
        }
        i += 1;
    }
    let [(d0, t0), (d1, t1), (d2, t2)] = found.as_slice() else {
        return;
    };
    if t0 != t1 || t1 != t2 || d0 - d1 != 8 || d1 - d2 != 8 || *d2 <= 0 || *d0 >= 0x4000 {
        return;
    }
    let disconnect: unsafe extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(*t0) };
    for disp in [*d0, *d1, *d2] {
        unsafe { disconnect((model as *mut u8).offset(disp as isize).cast()) };
    }
}

fn with_signal_name<R>(
    meta: *const c_void,
    local_idx: c_int,
    f: impl FnOnce(&[u8]) -> R,
) -> Option<R> {
    if local_idx < 0 {
        return None;
    }
    type MethodOffset = unsafe extern "C" fn(*const c_void) -> c_int;
    type Method = unsafe extern "C" fn(*const c_void, *mut [usize; 2], c_int) -> *mut [usize; 2];
    type Name = unsafe extern "C" fn(*const [usize; 2], *mut Shared) -> *mut Shared;
    static FNS: OnceLock<Option<(MethodOffset, Method, Name)>> = OnceLock::new();
    let &(offset, method, name) = FNS
        .get_or_init(|| {
            Some((
                bind_dyn("Qt5Core.dll", "?methodOffset@QMetaObject@@QEBAHXZ").ok()?,
                bind_dyn(
                    "Qt5Core.dll",
                    "?method@QMetaObject@@QEBA?AVQMetaMethod@@H@Z",
                )
                .ok()?,
                bind_dyn("Qt5Core.dll", "?name@QMetaMethod@@QEBA?AVQByteArray@@XZ").ok()?,
            ))
        })
        .as_ref()?;
    let q = qt().ok()?;
    let mut mm = [0usize; 2];
    let mut bytes = Shared(std::ptr::null_mut());
    // SAFETY: Qt5 QMetaObject/QMetaMethod getters on the live QMetaObject passed to activate.
    let out = unsafe {
        method(meta, &mut mm, offset(meta) + local_idx);
        name(&mm, &mut bytes);
        let d = bytes.0;
        (!d.is_null()).then(|| {
            f(std::slice::from_raw_parts(
                (d as *const u8).offset((*d).offset),
                (*d).size as usize,
            ))
        })
    };
    q.release(bytes, 1);
    out
}

unsafe extern "C-unwind" fn meta_activate(
    s: QObject,
    m: *const c_void,
    i: c_int,
    a: *mut *mut c_void,
) {
    let _ours = crate::trace::Ours;
    let kind = hidden_output_kind(m);
    if kind == 3 {
        // SAFETY: activate's arguments for this signal: a[0] is the return slot.
        let arg = |n| unsafe { *a.add(n) };
        let swallow = with_signal_name(m, i, |name| {
            match name {
                // (traceId, isRefreshTokenCached, isAddAccount)
                b"showLoginBrowser" => {
                    crate::signin::wanted(unsafe { *arg(3).cast::<bool>() });
                }
                b"showExternalPKCEDialog" | b"showExternalPKCEErrorDialog" => {
                    crate::signin::dialog(String::new());
                }
                b"showAuthErrorDialog" => crate::signin::dialog(unsafe { borrowed(arg(1)) }),
                b"queueOnLoginError" => {
                    return crate::signin::on_login_error(&unsafe { borrowed(arg(1)) });
                }
                // On this Studio closes its own page, of which there is none: it would crash.
                b"finishExternalAuthentication" => crate::signin::answered(),
                b"loggedOut" => {
                    crate::signin::left();
                    return false;
                }
                _ => return false,
            }
            true
        });
        // The shell shows the login page and its errors, never Studio's dialogs.
        if swallow == Some(true) {
            return;
        }
    } else if kind == 4 {
        let swallow = with_signal_name(m, i, |name| match name {
            b"userContextInitialized" => {
                crate::signin::known();
                false
            }
            b"userContextFailedToInitialize" => crate::signin::on_user_context_failed(),
            _ => false,
        })
        .unwrap_or(false);
        if swallow {
            return;
        }
    } else if kind == 5 {
        with_signal_name(m, i, |name| match name {
            b"placeOpenStarted" => LOADING_UNIVERSE.store(true, Release),
            b"localFileLoadComplete"
            | b"universeResourceLoadingCompleted"
            | b"placeDocumentClosed" => {
                LOADING_UNIVERSE.store(false, Release);
            }
            _ => {}
        });
    } else if kind != 0 {
        if kind == 2 {
            unsafe { disconnect_output_model(s, m) };
        }
        return;
    }
    let f: unsafe extern "C-unwind" fn(QObject, *const c_void, c_int, *mut *mut c_void) =
        unsafe { std::mem::transmute(META_GENUINE[0].load(Relaxed)) };
    unsafe { f(s, m, i, a) };
}

static LOAD_LIBRARY: [std::sync::atomic::AtomicUsize; 2] =
    [const { std::sync::atomic::AtomicUsize::new(0) }; 2];

fn is_d3d9_a(name: *const u8) -> bool {
    if name.is_null() {
        return false;
    }
    // SAFETY: NUL-terminated ANSI module path.
    let bytes = unsafe { std::ffi::CStr::from_ptr(name.cast()) }.to_bytes();
    let tail = bytes
        .rsplit(|&b| b == b'\\' || b == b'/')
        .next()
        .unwrap_or(bytes);
    tail.eq_ignore_ascii_case(b"d3d9.dll") || tail.eq_ignore_ascii_case(b"d3d9")
}

fn is_d3d9_w(name: *const u16) -> bool {
    if name.is_null() {
        return false;
    }
    // SAFETY: NUL-terminated UTF-16 module path.
    let mut len = 0usize;
    unsafe {
        while *name.add(len) != 0 {
            len += 1;
        }
    }
    let units = unsafe { std::slice::from_raw_parts(name, len) };
    let tail = units
        .rsplit(|&c| c == b'\\' as u16 || c == b'/' as u16)
        .next()
        .unwrap_or(units);
    let eq = |lit: &[u8]| {
        tail.len() == lit.len()
            && tail
                .iter()
                .zip(lit)
                .all(|(&c, &b)| c < 128 && (c as u8).eq_ignore_ascii_case(&b))
    };
    eq(b"d3d9.dll") || eq(b"d3d9")
}

unsafe extern "system" fn load_library_a(name: *const u8) -> *mut c_void {
    if is_d3d9_a(name) {
        unsafe { windows_sys::Win32::Foundation::SetLastError(126) };
        return std::ptr::null_mut();
    }
    let genuine: unsafe extern "system" fn(*const u8) -> *mut c_void =
        unsafe { std::mem::transmute(LOAD_LIBRARY[0].load(Relaxed)) };
    unsafe { genuine(name) }
}

unsafe extern "system" fn load_library_w(name: *const u16) -> *mut c_void {
    if is_d3d9_w(name) {
        unsafe { windows_sys::Win32::Foundation::SetLastError(126) };
        return std::ptr::null_mut();
    }
    let genuine: unsafe extern "system" fn(*const u16) -> *mut c_void =
        unsafe { std::mem::transmute(LOAD_LIBRARY[1].load(Relaxed)) };
    unsafe { genuine(name) }
}

fn normalize_cwd() {
    use windows_sys::Win32::System::Environment::{GetCurrentDirectoryW, SetCurrentDirectoryW};
    let mut buf = [0u16; 512];
    // SAFETY: valid buffer; returns code units excluding NUL.
    let n = unsafe { GetCurrentDirectoryW(buf.len() as u32, buf.as_mut_ptr()) } as usize;
    const PREFIX: [u16; 4] = [b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
    if n >= 7
        && n < buf.len()
        && buf[..4] == PREFIX
        && buf[5] == b':' as u16
        && buf[6] == b'\\' as u16
        && n - 4 < 248
    {
        buf[n] = 0;
        // SAFETY: NUL-terminated standard drive path stripped of `\\?\`.
        if unsafe { SetCurrentDirectoryW(buf[4..].as_ptr()) } != 0 {
            line(format_args!("qt: normalized verbatim CWD"));
        }
    }
}

unsafe extern "C" fn rounding_policy(policy: c_int) {
    let genuine: unsafe extern "C" fn(c_int) =
        unsafe { std::mem::transmute(ROUNDING_POLICY.load(Relaxed)) };
    unsafe { genuine(policy) };
    match bind_dyn::<unsafe extern "C" fn(c_int, bool)>(
        "Qt5Core.dll",
        "?setAttribute@QCoreApplication@@SAXW4ApplicationAttribute@Qt@@_N@Z",
    ) {
        // SAFETY: a static setter, on the main thread before the application exists.
        Ok(set) => unsafe { set(AA_DISABLE_HIGH_DPI_SCALING, true) },
        Err(e) => crate::trace::fault(crate::worker::code::QT, &e),
    }
    line(format_args!("qt: high-DPI scaling disabled"));
    crate::signin::enter();
    crate::stacks::IN_QT.store(true, Relaxed);
}

// ---------------------------------------------------------------------------------------
// Lock files.

const LOCK_NEW: &str = "??0QLockFile@@QEAA@AEBVQString@@@Z";
const LOCK_DROP: &str = "??1QLockFile@@QEAA@XZ";
const LOCK_TRY: &str = "?tryLock@QLockFile@@QEAA_NH@Z";
static LOCK_GENUINE: [std::sync::atomic::AtomicUsize; 3] =
    [const { std::sync::atomic::AtomicUsize::new(0) }; 3];
/// The engine's live `QLockFile`s, such as the open place's `.lock`.
static LOCKS: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());

unsafe extern "C" fn lock_new(this: QObject, name: *const c_void) -> QObject {
    let genuine: unsafe extern "C" fn(QObject, *const c_void) -> QObject =
        unsafe { std::mem::transmute(LOCK_GENUINE[0].load(Relaxed)) };
    let made = unsafe { genuine(this, name) };
    LOCKS.lock().unwrap().push(this as usize);
    made
}

unsafe extern "C" fn lock_drop(this: QObject) {
    let genuine: unsafe extern "C" fn(QObject) =
        unsafe { std::mem::transmute(LOCK_GENUINE[1].load(Relaxed)) };
    LOCKS.lock().unwrap().retain(|&l| l != this as usize);
    unsafe { genuine(this) }
}

/// Whether the Clip Editor's pose stands on its rig, and until when it may not.
static POSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static REST_UNTIL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn tick() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
}

/// `posed(true)` before a clip poses its rig, false while a save needs it at rest;
/// `posed(false)` once it is back.
pub fn posed(on: bool) -> bool {
    POSED.store(on, SeqCst);
    let may = !on || tick() >= REST_UNTIL.load(SeqCst);
    if !may {
        POSED.store(false, SeqCst);
    }
    may
}

/// The engine takes the lock of the file it saves to, autosaves included, right before it reads
/// the place: a rig shown in a pose gets the moment it needs to come back to rest.
unsafe extern "C" fn lock_try(this: QObject, timeout: c_int) -> bool {
    crate::plugins::unpark_for(5000);
    let start = tick();
    REST_UNTIL.store(start + 40, SeqCst);
    let waited = POSED.load(SeqCst);
    while POSED.load(SeqCst) && tick() < start + 100 {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    if waited {
        line(format_args!(
            "save: waited for the rig, posed {}",
            POSED.load(SeqCst)
        ));
    }
    // Studio makes its folder for recovery copies only when it starts. Whoever clears the temporary
    // files of a long session takes it away while it is empty, and no copy would come any more.
    if let Some(copies) = crate::fs::autosaves() {
        let _ = std::fs::create_dir_all(copies);
    }
    let genuine: unsafe extern "C" fn(QObject, c_int) -> bool =
        unsafe { std::mem::transmute(LOCK_GENUINE[2].load(Relaxed)) };
    unsafe { genuine(this, timeout) }
}

/// Release every lock the engine holds, as its teardown would: Qt closes and removes each
/// lock file. Returns how many were held.
pub fn release_locks() -> Result<usize, String> {
    let held: unsafe extern "C" fn(QObject) -> bool =
        bind_dyn("Qt5Core.dll", "?isLocked@QLockFile@@QEBA_NXZ")?;
    let unlock: unsafe extern "C" fn(QObject) =
        bind_dyn("Qt5Core.dll", "?unlock@QLockFile@@QEAAXXZ")?;
    let mut released = 0;
    for &l in LOCKS.lock().unwrap().iter() {
        // SAFETY: a constructed, not yet destroyed QLockFile.
        unsafe {
            if held(l as QObject) {
                unlock(l as QObject);
                released += 1;
            }
        }
    }
    Ok(released)
}

// ---------------------------------------------------------------------------------------
// High-resolution timers.
//
// The host and Qt run periodic multimedia timers of a few milliseconds (Qt for each
// precise timer of 20 ms or less) that wake winmm's timer thread whether or not the engine
// steps. While the frame gate holds the engine they are killed, and recreated with the
// same arguments when it wakes. The caller has a number of ours, which its later `timeKillEvent`
// maps to the live timer, or completes by itself while paused. winmm gives the number of a timer
// it has ended to another one some day.

static TIME_SET_EVENT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static TIME_KILL_EVENT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
const TIME_PERIODIC: u32 = 1;
/// Fast periodic timers: (id the caller holds, live id or 0 while paused, arguments).
static FAST: std::sync::Mutex<Vec<(u32, u32, [usize; 5])>> = std::sync::Mutex::new(Vec::new());
/// Above the numbers of winmm, which count up from 16.
const OURS: u32 = 1 << 31;
static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn set_event(args: [usize; 5]) -> u32 {
    let genuine: unsafe extern "system" fn(u32, u32, usize, usize, u32) -> u32 =
        unsafe { std::mem::transmute(TIME_SET_EVENT.load(Relaxed)) };
    // Wine ends the thread of these timers with the last of them and starts another for the next,
    // two or three times a second in an engine at rest: one timer that does nothing keeps it.
    static KEPT: std::sync::Once = std::sync::Once::new();
    unsafe extern "system" fn nothing(_: u32, _: u32, _: usize, _: usize, _: usize) {}
    if crate::window::wine().is_some() {
        // SAFETY: a function without data, once a minute.
        KEPT.call_once(|| unsafe {
            genuine(
                60_000,
                1000,
                nothing as *const () as usize,
                0,
                TIME_PERIODIC,
            );
        });
    }
    // SAFETY: the caller's own timeSetEvent arguments; its callback data outlives the timer.
    unsafe {
        genuine(
            args[0] as u32,
            args[1] as u32,
            args[2],
            args[3],
            args[4] as u32,
        )
    }
}

fn kill_event(id: u32) -> u32 {
    let genuine: unsafe extern "system" fn(u32) -> u32 =
        unsafe { std::mem::transmute(TIME_KILL_EVENT.load(Relaxed)) };
    // SAFETY: winmm validates the id.
    unsafe { genuine(id) }
}

unsafe extern "system" fn time_set_event(
    delay: u32,
    res: u32,
    cb: usize,
    user: usize,
    flags: u32,
) -> u32 {
    let mut fast = FAST.lock().unwrap();
    let args = [delay as usize, res as usize, cb, user, flags as usize];
    let live = set_event(args);
    if live == 0 || flags & TIME_PERIODIC == 0 || delay > 20 {
        return live;
    }
    let id = OURS | NEXT.fetch_add(1, Relaxed);
    fast.push((id, live, args));
    line(format_args!(
        "qt: periodic multimedia timer {live} every {delay} ms"
    ));
    id
}

unsafe extern "system" fn time_kill_event(id: u32) -> u32 {
    let mut fast = FAST.lock().unwrap();
    let live = fast
        .iter()
        .position(|f| f.0 == id)
        .map_or(id, |i| fast.swap_remove(i).1);
    drop(fast);
    if live == 0 { 0 } else { kill_event(live) }
}

/// Stop or restart the fast periodic timers.
pub fn pause_fast_timers(pause: bool) {
    if !Speed::FastTimers.on() {
        return;
    }
    for (_, live, args) in FAST.lock().unwrap().iter_mut() {
        if pause && *live != 0 && kill_event(*live) == 0 {
            *live = 0;
        } else if !pause && *live == 0 {
            // The host's, which has no data, keeps the clock that its steps go by. Else the first
            // ones after a rest, and all they draw, would still be in the time before.
            let clock = args[3] == 0;
            if clock {
                crate::luau::own_work::set_clock();
            }
            *live = set_event(*args);
            if clock {
                ring(*live, args);
            }
        }
    }
}

fn ring(live: u32, args: &[usize; 5]) {
    type Ring = unsafe extern "system" fn(u32, u32, usize, usize, usize);
    // SAFETY: what winmm calls each millisecond; it lets one thread in at a time.
    unsafe { std::mem::transmute::<usize, Ring>(args[2])(live, 0, 0, 0, 0) };
}

/// Bring the clock that the host's steps go by up to now, while its timer stands still.
pub fn set_clock() {
    let fast = FAST.lock().unwrap();
    for (id, _, args) in fast
        .iter()
        .filter(|(_, live, args)| *live == 0 && args[3] == 0)
    {
        crate::luau::own_work::set_clock();
        ring(*id, args);
    }
}

// ---------------------------------------------------------------------------------------
// Plugin widgets.

/// Release per-place Qt widgets Studio leaves attached to persistent host widgets on place close.
/// Main thread only.
pub fn reap_closed_widgets() {
    if !Speed::ReapWidgets.on() {
        return;
    }
    let Ok(q) = qt() else { return };
    let Ok(children_fn) = bind_dyn::<unsafe extern "C" fn(QObject) -> *const *const ListData>(
        "Qt5Core.dll",
        "?children@QObject@@QEBAAEBV?$QList@PEAVQObject@@@@XZ",
    ) else {
        return;
    };
    let Ok(delete_later) =
        bind_dyn::<unsafe extern "C" fn(QObject)>("Qt5Core.dll", "?deleteLater@QObject@@QEAAXXZ")
    else {
        return;
    };
    let class_of = |obj: QObject| -> &str {
        unsafe {
            let meta: unsafe extern "C" fn(QObject) -> *const c_void =
                std::mem::transmute(**(obj as *const *const usize));
            std::ffi::CStr::from_ptr((q.class_name)(meta(obj)))
                .to_str()
                .unwrap_or("")
        }
    };
    let kids_of = |obj: QObject| -> Vec<QObject> {
        unsafe {
            let d = *children_fn(obj);
            if d.is_null() {
                return Vec::new();
            }
            let len = ((*d).end - (*d).begin).max(0) as usize;
            std::slice::from_raw_parts((*d).array.as_ptr().add((*d).begin as usize), len).to_vec()
        }
    };
    let mut reaped = 0usize;
    for w in q.widgets() {
        match class_of(w) {
            "RBX::Studio::QEngineWidget"
                if object_name(w as usize).ok().as_deref() == Some("HiddenEngineWidget") =>
            {
                for child in kids_of(w) {
                    if class_of(child) == "QFrame"
                        && object_name(child as usize).ok().as_deref() == Some("")
                    {
                        unsafe { delete_later(child) };
                        reaped += 1;
                    }
                }
            }
            "RBX::Studio::CommandToolBarWidget" => {
                let views: Vec<QObject> = kids_of(w)
                    .into_iter()
                    .filter(|&c| {
                        object_name(c as usize).ok().as_deref() == Some("commandHistoryView")
                    })
                    .collect();
                for &old in &views[..views.len().saturating_sub(1)] {
                    unsafe { delete_later(old) };
                    reaped += 1;
                }
            }
            _ => {}
        }
    }
    if reaped > 0 && crate::trace::enabled() {
        line(format_args!(
            "qt: reaped {reaped} orphaned closed-place widgets"
        ));
    }
}

/// `QObject::parent()`, inline in Qt 5: `d_ptr->parent`, after `QObjectData`'s vptr and q_ptr.
pub fn parent(obj: usize) -> usize {
    // SAFETY: a live QObject; its d-pointer follows the vptr.
    unsafe { *((*((obj + 8) as *const usize) + 16) as *const usize) }
}

/// Every live widget. Main thread.
#[cfg(feature = "oracle")]
pub fn widgets() -> Result<Vec<usize>, String> {
    Ok(qt()?.widgets().into_iter().map(|w| w as usize).collect())
}

/// The native widget of `hwnd`, or 0. Main thread.
pub fn find(hwnd: usize) -> usize {
    // SAFETY: static QWidget::find; null for windows that are not native widgets.
    qt().map_or(0, |q| unsafe { (q.widget_find)(hwnd) } as usize)
}

/// Call `f` with a `const QString&` holding `s`.
pub fn with_string<R>(s: &str, f: impl FnOnce(*const c_void) -> R) -> Result<R, String> {
    let q = qt()?;
    let text = q.string(s);
    let r = f(&text as *const Shared as *const c_void);
    q.release(text, 2);
    Ok(r)
}

fn main_window() -> Option<QObject> {
    let mut all = qt().ok()?.widgets().into_iter();
    all.find(|&w| inherits(w as usize, c"RBX::Studio::MainWindow"))
}

/// ActionManager reparents and adds registered actions to the main window
/// (0x29f8fe7, 0x29f8968). QuickOpenStudioDependence also takes its direct
/// QAction children (0x29f6b3b). Only strings leave the Qt main thread.
pub fn quick_actions() -> Result<Vec<[String; 3]>, String> {
    let q = qt()?;
    let Some(w) = main_window() else {
        return Ok(Vec::new());
    };
    let visible: unsafe extern "C" fn(QObject) -> bool =
        bind_dyn("Qt5Widgets.dll", "?isVisible@QAction@@QEBA_NXZ")?;
    let tip: unsafe extern "C" fn(QObject, *mut Shared) -> *mut Shared =
        bind_dyn("Qt5Widgets.dll", "?toolTip@QAction@@QEBA?AVQString@@XZ")?;
    let mut found = empty_list() as *mut ListData;
    let any = Shared(export("Qt5Core.dll", "?shared_null@QArrayData@@2QBU1@B")? as _);
    // SAFETY: null QString matches any name. FindDirectChildrenOnly is zero.
    unsafe { (q.find_children)(w, &any, q.action_meta, &mut found, 0) };
    let mut seen = std::collections::HashSet::new();
    let mut rows = Vec::new();
    for a in widget_actions(w as usize)?
        .into_iter()
        .chain(q.list(found).into_iter().map(|a| a as usize))
    {
        if !seen.insert(a) {
            continue;
        }
        let a = a as QObject;
        let name = q.string_member(a, q.object_name);
        if name.is_empty() {
            continue;
        }
        // SAFETY: a live QAction. Disabled actions still match. Empty text
        // masks hidden actions from the prepared menu and plugin lists.
        if unsafe { visible(a) } {
            rows.push([
                name,
                q.string_member(a, q.action_text),
                q.string_member(a, tip),
            ]);
        } else {
            rows.push([name, String::new(), String::new()]);
        }
    }
    Ok(rows)
}

/// The actions shown by `widget`, in order. Main thread.
pub fn widget_actions(widget: usize) -> Result<Vec<usize>, String> {
    let q = qt()?;
    let mut list: *mut ListData = std::ptr::null_mut();
    // SAFETY: const member QWidget::actions with a hidden return slot.
    unsafe { (q.widget_actions)(widget as QObject, &mut list) };
    Ok(q.list(list).into_iter().map(|a| a as usize).collect())
}

/// `action`'s text and enabled state. Main thread.
pub fn action_state(action: usize) -> Result<(String, bool), String> {
    let q = qt()?;
    let a = action as QObject;
    // SAFETY: const members of a live QAction.
    Ok((q.string_member(a, q.action_text), unsafe {
        (q.action_enabled)(a)
    }))
}

/// `action`'s shortcut as QMenu shows it. Main thread.
pub fn action_shortcut(action: usize) -> Result<String, String> {
    let shortcut: unsafe extern "C" fn(QObject, &mut *mut c_void) = bind_dyn(
        "Qt5Widgets.dll",
        "?shortcut@QAction@@QEBA?AVQKeySequence@@XZ",
    )?;
    let display: unsafe extern "C" fn(&*mut c_void, *mut Shared, i32) -> *mut Shared = bind_dyn(
        "Qt5Gui.dll",
        "?toString@QKeySequence@@QEBA?AVQString@@W4SequenceFormat@1@@Z",
    )?;
    let drop_key: unsafe extern "C" fn(&mut *mut c_void) =
        bind_dyn("Qt5Gui.dll", "??1QKeySequence@@QEAA@XZ")?;
    let (mut keys, mut text) = (std::ptr::null_mut(), Shared(std::ptr::null_mut()));
    // SAFETY: a live QAction; QKeySequence is one d-pointer, returned through a hidden slot.
    unsafe {
        shortcut(action as QObject, &mut keys);
        display(&keys, &mut text, 0);
        drop_key(&mut keys);
    }
    Ok(qt()?.text(text))
}

/// `QAction::activate(Trigger)`. Main thread.
pub fn activate(action: usize) -> Result<(), String> {
    // SAFETY: a live QAction; ActionEvent::Trigger is 0.
    unsafe { (qt()?.action_activate)(action as QObject, 0) };
    Ok(())
}

/// LanguagePropertyItem compares QLocale names, preserving an empty system default.
pub fn locale_name(code: &str) -> Result<String, String> {
    if code.is_empty() {
        return Ok(String::new());
    }
    let q = qt()?;
    let new: unsafe extern "C" fn(*mut usize, *const c_void) =
        bind_dyn("Qt5Core.dll", "??0QLocale@@QEAA@AEBVQString@@@Z")?;
    let name: unsafe extern "C" fn(*const usize, *mut Shared) =
        bind_dyn("Qt5Core.dll", "?name@QLocale@@QEBA?AVQString@@XZ")?;
    let drop: unsafe extern "C" fn(*mut usize) = bind_dyn("Qt5Core.dll", "??1QLocale@@QEAA@XZ")?;
    let (mut locale, mut text) = (0usize, Shared(std::ptr::null_mut()));
    // SAFETY: QLocale is one d-pointer. Both reentrant QtCore values are local to this call.
    unsafe {
        with_string(code, |s| new(&mut locale, s))?;
        name(&locale, &mut text);
        drop(&mut locale);
    }
    Ok(q.text(text))
}

/// Studio's `tr(key)` in the context of the QMetaObject at `meta`; with `default`, that number
/// formatted by the default QLocale (`'g'`, 6 digits) into the text's `%1`, as the Settings
/// tree names an entry. Main thread.
pub fn tr(meta: usize, key: *const c_char, default: Option<f64>) -> Result<String, String> {
    type Tr = unsafe extern "C" fn(usize, *mut Shared, *const c_char, *const c_char, c_int);
    type Locale = unsafe extern "C" fn(*mut usize);
    type Number = unsafe extern "C" fn(*const usize, *mut Shared, f64, c_char, c_int);
    type Arg = unsafe extern "C" fn(*const Shared, *mut Shared, *const Shared, c_int, u16);
    let q = qt()?;
    let tr: Tr = bind_dyn("Qt5Core.dll", "?tr@QMetaObject@@QEBA?AVQString@@PEBD0H@Z")?;
    let mut text = Shared(std::ptr::null_mut());
    // SAFETY: a const member of a live QMetaObject, returning QString through a hidden slot.
    unsafe { tr(meta, &mut text, key, std::ptr::null(), -1) };
    let Some(default) = default else {
        return Ok(q.text(text));
    };
    let new: Locale = bind_dyn("Qt5Core.dll", "??0QLocale@@QEAA@XZ")?;
    let drop: Locale = bind_dyn("Qt5Core.dll", "??1QLocale@@QEAA@XZ")?;
    let number: Number = bind_dyn("Qt5Core.dll", "?toString@QLocale@@QEBA?AVQString@@NDH@Z")?;
    let arg: Arg = bind_dyn("Qt5Core.dll", "?arg@QString@@QEBA?AV1@AEBV1@HVQChar@@@Z")?;
    let (mut locale, mut digits) = (0usize, Shared(std::ptr::null_mut()));
    let mut named = Shared(std::ptr::null_mut());
    // SAFETY: QLocale is one d-pointer; the QStrings return through hidden slots.
    unsafe {
        new(&mut locale);
        number(&locale, &mut digits, default, b'g' as c_char, 6);
        drop(&mut locale);
        arg(&text, &mut named, &digits, 0, u16::from(b' '));
    }
    q.release(text, 2);
    q.release(digits, 2);
    Ok(q.text(named))
}

/// `obj`'s descendants of the Qt5Widgets class `class`, those named `name` if given. Main
/// thread.
pub fn children(obj: usize, class: &str, name: Option<&str>) -> Result<Vec<usize>, String> {
    let meta = export(
        "Qt5Widgets.dll",
        &format!("?staticMetaObject@{class}@@2UQMetaObject@@B"),
    )?;
    matching_children(obj, meta, name, true)
}

fn matching_children(
    obj: usize,
    meta: *const c_void,
    name: Option<&str>,
    recursive: bool,
) -> Result<Vec<usize>, String> {
    let q = qt()?;
    // A null QString (QArrayData::shared_null) matches every name.
    let needle = match name {
        Some(n) => q.string(n),
        None => Shared(export("Qt5Core.dll", "?shared_null@QArrayData@@2QBU1@B")? as _),
    };
    let mut found = empty_list() as *mut ListData;
    // SAFETY: a live QObject; qt_qFindChildren_helper casts by `meta`.
    unsafe { (q.find_children)(obj as QObject, &needle, meta, &mut found, recursive.into()) };
    q.release(needle, 2);
    Ok(q.list(found).into_iter().map(|c| c as usize).collect())
}

/// The QString the const Qt5Widgets member `symbol` of `obj` returns. Main thread.
pub fn string_of(obj: usize, symbol: &str) -> Result<String, String> {
    let q = qt()?;
    Ok(q.string_member(obj as QObject, bind_dyn("Qt5Widgets.dll", symbol)?))
}

/// How long a list view collects keys for keyboardSearch. Main thread.
pub fn keyboard_interval() -> u64 {
    bind_dyn::<extern "C" fn() -> i32>(
        "Qt5Widgets.dll",
        "?keyboardInputInterval@QApplication@@SAHXZ",
    )
    .map_or(0, |get| get() as u64)
}

/// A StudioUtilities getter returning QString through a hidden slot on the main thread.
///
/// # Safety
/// `f` must be a live host function with signature QString().
pub unsafe fn static_string(f: usize) -> Result<String, String> {
    let q = qt()?;
    // SAFETY: caller provides the corresponding host function.
    let get: unsafe extern "C" fn(*mut Shared) -> *mut Shared = unsafe { std::mem::transmute(f) };
    let mut text = Shared(std::ptr::null_mut());
    unsafe { get(&mut text) };
    Ok(q.text(text))
}

/// The QString the host function `QString f(int)` at `f` returns for `arg`. Main thread.
pub fn string_for(f: usize, arg: u32) -> Result<String, String> {
    let q = qt()?;
    // SAFETY: the caller names such a function; it returns through a hidden slot first.
    let get: unsafe extern "C" fn(*mut Shared, u32) -> *mut Shared =
        unsafe { std::mem::transmute(f) };
    let mut text = Shared(std::ptr::null_mut());
    // SAFETY: as above.
    unsafe { get(&mut text, arg) };
    Ok(q.text(text))
}

/// Whether `obj` is or derives from the class named `name`: its `qt_metacast`, the second
/// virtual of every QObject.
pub fn inherits(obj: usize, name: &core::ffi::CStr) -> bool {
    type Cast = unsafe extern "C" fn(QObject, *const c_char) -> *mut c_void;
    // SAFETY: a live QObject's vtable.
    unsafe {
        let cast: Cast = std::mem::transmute(*(*(obj as *const *const usize)).add(1));
        !cast(obj as QObject, name.as_ptr()).is_null()
    }
}

pub fn meta(obj: usize) -> usize {
    // SAFETY: QObject::metaObject is the first virtual of every QObject.
    unsafe {
        let meta: unsafe extern "C" fn(usize) -> usize =
            std::mem::transmute(**(obj as *const *const usize));
        meta(obj)
    }
}

/// The class name of `obj`'s meta object.
pub fn class_name(obj: usize) -> Result<String, String> {
    let q = qt()?;
    // SAFETY: the name is the meta object's own.
    let name = unsafe { std::ffi::CStr::from_ptr((q.class_name)(meta(obj) as _)) };
    Ok(name.to_string_lossy().into_owned())
}

/// `widget`'s window title. Main thread.
pub fn window_title(widget: usize) -> Result<String, String> {
    let q = qt()?;
    let title: unsafe extern "C" fn(QObject, *mut Shared) -> *mut Shared =
        bind_dyn("Qt5Widgets.dll", "?windowTitle@QWidget@@QEBA?AVQString@@XZ")?;
    let mut text = Shared(std::ptr::null_mut());
    // SAFETY: a const member of a live widget, returning QString through a hidden slot.
    unsafe { title(widget as QObject, &mut text) };
    Ok(q.text(text))
}

/// Show the tab group of a live dock without changing which of its tabs is selected.
pub fn show_dock_tab(panel: usize) {
    let Ok(q) = qt() else { return };
    let tab = parent(panel);
    // SAFETY: the dock and its parent are live QWidgets on the main thread.
    if tab != 0
        && !unsafe { (q.widget_visible)(panel as QObject) }
        && class_name(tab).as_deref() == Ok("Qtitan::DockTabbedLayoutPanel")
        && !unsafe { (q.widget_visible)(tab as QObject) }
    {
        unsafe { (q.show_widget)(tab as QObject) };
    }
}

/// Whether Qt is showing this widget, even on a hidden desktop. Main thread.
pub fn visible(hwnd: usize) -> bool {
    let w = find(hwnd);
    // SAFETY: QWidget::find just returned this live widget.
    w != 0 && qt().is_ok_and(|q| unsafe { (q.widget_visible)(w as QObject) })
}

pub fn set_visible(hwnd: usize, visible: bool) -> Result<(), String> {
    let q = qt()?;
    let w = find(hwnd);
    if w != 0 {
        // SAFETY: live QWidget on the main thread.
        unsafe {
            if visible {
                // A dock may be a tab behind another one in Studio's own window: its parents
                // are hidden then, and it would never draw.
                let mut w = w;
                while w != 0 && !(q.widget_visible)(w as QObject) {
                    (q.show_widget)(w as QObject);
                    w = parent(w);
                }
            } else {
                HIDING.store(true, Relaxed);
                (q.hide_widget)(w as QObject);
                HIDING.store(false, Relaxed);
            }
        }
    }
    Ok(())
}

pub fn malloc(size: usize) -> Result<*mut c_void, String> {
    // SAFETY: the C runtime Qt deletes with.
    Ok(unsafe { (qt()?.malloc)(size) })
}

type Variant = [usize; 2];

/// `QSettings()` on Studio's main thread: each of `set` (a bool, a string, a byte array, or null
/// for remove), then each of `get` as toBool and toByteArray give it.
///
/// # Safety
/// Studio's main thread, with Qt5Core loaded.
pub unsafe fn settings(
    get: &[String],
    set: &[(String, serde_json::Value)],
) -> Result<Vec<(bool, Vec<u8>)>, String> {
    let c = "Qt5Core.dll";
    let new: unsafe extern "C" fn(*mut [usize; 2], usize) =
        bind_dyn(c, "??0QSettings@@QEAA@PEAVQObject@@@Z")?;
    let free: unsafe extern "C" fn(*mut [usize; 2]) = bind_dyn(c, "??1QSettings@@UEAA@XZ")?;
    let value: unsafe extern "C" fn(
        *const [usize; 2],
        *mut Variant,
        *const *mut c_void,
        *const Variant,
    ) -> *mut Variant = bind_dyn(
        c,
        "?value@QSettings@@QEBA?AVQVariant@@AEBVQString@@AEBV2@@Z",
    )?;
    let set_value: unsafe extern "C" fn(*mut [usize; 2], *const *mut c_void, *const Variant) =
        bind_dyn(c, "?setValue@QSettings@@QEAAXAEBVQString@@AEBVQVariant@@@Z")?;
    let remove: unsafe extern "C" fn(*mut [usize; 2], *const *mut c_void) =
        bind_dyn(c, "?remove@QSettings@@QEAAXAEBVQString@@@Z")?;
    let null: unsafe extern "C" fn(*mut Variant) = bind_dyn(c, "??0QVariant@@QEAA@XZ")?;
    let string: unsafe extern "C" fn(*mut Variant, *const *mut c_void) =
        bind_dyn(c, "??0QVariant@@QEAA@AEBVQString@@@Z")?;
    let boolean: unsafe extern "C" fn(*mut Variant, bool) = bind_dyn(c, "??0QVariant@@QEAA@_N@Z")?;
    let array: unsafe extern "C" fn(*mut Variant, *const usize) =
        bind_dyn(c, "??0QVariant@@QEAA@AEBVQByteArray@@@Z")?;
    let drop_variant: unsafe extern "C" fn(*mut Variant) = bind_dyn(c, "??1QVariant@@QEAA@XZ")?;
    let to_bool: unsafe extern "C" fn(*const Variant) -> bool =
        bind_dyn(c, "?toBool@QVariant@@QEBA_NXZ")?;
    let to_array: unsafe extern "C" fn(*const Variant, *mut usize) -> *mut usize =
        bind_dyn(c, "?toByteArray@QVariant@@QEBA?AVQByteArray@@XZ")?;
    let new_array: unsafe extern "C" fn(*mut usize, *const u8, i32) =
        bind_dyn(c, "??0QByteArray@@QEAA@PEBDH@Z")?;
    let drop_array: unsafe extern "C" fn(*mut usize) = bind_dyn(c, "??1QByteArray@@QEAA@XZ")?;
    // SAFETY: Qt5Core's exports on objects of their own size, each destroyed after use.
    unsafe {
        let mut s = [0; 2];
        new(&mut s, 0);
        for (key, v) in set {
            line(format_args!("qsettings: set {key} {v}"));
            let mut variant = [0; 2];
            match v {
                serde_json::Value::Null => {
                    with_string(key, |k| remove(&mut s, k.cast()))?;
                    continue;
                }
                serde_json::Value::String(text) => {
                    with_string(text, |t| string(&mut variant, t.cast()))?
                }
                serde_json::Value::Array(bytes) => {
                    let bytes: Vec<u8> = bytes
                        .iter()
                        .filter_map(|b| b.as_u64())
                        .map(|b| b as u8)
                        .collect();
                    let mut a = 0;
                    new_array(&mut a, bytes.as_ptr(), bytes.len() as i32);
                    array(&mut variant, &a);
                    drop_array(&mut a);
                }
                _ => boolean(&mut variant, *v == true),
            }
            with_string(key, |k| set_value(&mut s, k.cast(), &variant))?;
            drop_variant(&mut variant);
        }
        let mut out = Vec::new();
        for key in get {
            let (mut fallback, mut variant, mut a) = ([0; 2], [0; 2], 0);
            null(&mut fallback);
            with_string(key, |k| value(&s, &mut variant, k.cast(), &fallback))?;
            to_array(&variant, &mut a);
            // QArrayData: the size at 4, the offset from the header to the bytes at 16.
            let d = a as *const u8;
            let bytes = std::slice::from_raw_parts(
                d.offset(*(d.add(16) as *const isize)),
                *(d.add(4) as *const i32) as usize,
            );
            out.push((to_bool(&variant), bytes.to_vec()));
            drop_array(&mut a);
            drop_variant(&mut variant);
            drop_variant(&mut fallback);
        }
        free(&mut s);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn d3d9_filter_matches_only_d3d9_module_names() {
        for yes in [
            "d3d9",
            "d3d9.dll",
            "D3D9.DLL",
            r"C:\Windows\System32\d3d9.dll",
        ] {
            let a = std::ffi::CString::new(yes).unwrap();
            let w = crate::c16(yes);
            assert!(is_d3d9_a(a.as_ptr().cast()), "{yes}");
            assert!(is_d3d9_w(w.as_ptr()), "{yes}");
        }
        for no in ["", "d3d11.dll", "d3d9_43.dll", "myd3d9.dll", "dxgi.dll"] {
            let a = std::ffi::CString::new(no).unwrap();
            let w = crate::c16(no);
            assert!(!is_d3d9_a(a.as_ptr().cast()), "{no}");
            assert!(!is_d3d9_w(w.as_ptr()), "{no}");
        }
        assert!(!is_d3d9_a(std::ptr::null()));
        assert!(!is_d3d9_w(std::ptr::null()));
    }

    #[test]
    fn hidden_images_match_only_their_qt_resource_folders() {
        let path = |s: &str| s.encode_utf16().collect::<Vec<_>>();
        let banner = |s: &str| image_under(&path(s), ":/images/StartPage/");
        let frame = |s: &str| device_frame(&path(s));
        assert!(banner(":/images/StartPage/header_background.png"));
        assert!(!banner(":/images/Ribbon/icon.png"));
        assert!(!banner(""));
        assert!(frame(":/images/DeviceWireframes/iPhone_16.png"));
        assert!(frame(":/images/KeyboardWireframes/keyboard.png"));
        assert!(!frame("C:/images/DeviceWireframes/user.png"));
        assert!(!frame(":/images/DeviceWireframesExtra/icon.png"));
    }

    /// Studio catches what is thrown in an event, where all of them come from.
    #[test]
    fn an_exception_of_studios_passes_our_work() {
        let null = std::ptr::null_mut;
        let mut slot = SlotObject {
            ref_: AtomicI32::new(1),
            impl_: slot_impl,
            // SAFETY: caught below.
            work: Some(Box::new(|| unsafe { crate::task::throws() })),
        };
        let call = || unsafe {
            slot_impl(
                1,
                &mut slot,
                null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        // SAFETY: nothing to drop here.
        assert!(!unsafe { crate::task::completes(call) });
    }

    #[test]
    fn a_call_for_an_object_that_is_gone_is_left_out() {
        static ENDED: AtomicI32 = AtomicI32::new(0);
        unsafe extern "C-unwind" fn end(
            what: c_int,
            _: *mut SlotObject,
            _: QObject,
            _: *mut *mut c_void,
            _: *mut bool,
        ) {
            assert_eq!(what, 0);
            ENDED.fetch_add(1, Relaxed);
        }
        let next = [0usize; 4];
        let mut freed = [next.as_ptr() as usize, 0];
        let mut slot = SlotObject {
            ref_: AtomicI32::new(1),
            impl_: end,
            work: None,
        };
        let obj: QObject = freed.as_mut_ptr().cast();
        assert_eq!(unsafe { receiver_kind(obj) }, None);
        assert!(unsafe { meta_invoke(obj, &mut slot, 2, std::ptr::null_mut()) });
        assert_eq!(ENDED.load(Relaxed), 1);
        // Its memory can be gone too.
        crate::stacks::hear_faults();
        for obj in [8usize, 1 << 60] {
            assert_eq!(unsafe { receiver_kind(obj as QObject) }, None);
        }
    }
}

#[test]
fn a_number_that_winmm_gives_again_ends_its_own_timer() {
    static ENDED: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
    unsafe extern "system" fn set(_: u32, _: u32, user: usize, _: usize, _: u32) -> u32 {
        user as u32
    }
    unsafe extern "system" fn kill(id: u32) -> u32 {
        ENDED.lock().unwrap().push(id);
        0
    }
    TIME_SET_EVENT.store(set as *const () as usize, Relaxed);
    TIME_KILL_EVENT.store(kill as *const () as usize, Relaxed);
    // SAFETY: the functions above, which give the number they are asked for.
    unsafe {
        let first = time_set_event(1, 0, 16, 1, TIME_PERIODIC);
        FAST.lock().unwrap()[0].1 = 33;
        let second = time_set_event(1, 0, 16, 1, TIME_PERIODIC);
        assert_eq!(time_kill_event(second), 0);
        assert_eq!(time_kill_event(first), 0);
        assert_eq!(time_kill_event(50), 0);
    }
    assert_eq!(*ENDED.lock().unwrap(), [16, 33, 50]);
}
