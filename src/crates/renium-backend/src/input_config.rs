//! Customize Shortcuts: Studio's RobloxInputConfigDialog, which ShortcutHelpAction (0x027c7860)
//! builds once, keeps and shows again, application modal. The engine never shows it: the shell
//! does, and the widget gets the state QWidget::show leaves, without a native window. Its hidden
//! widgets keep the state (the search filter, the model's shortcuts in their sort, the mouse
//! combo) and Studio's own code runs on them: the shell draws what they hold and sends each input
//! back to its widget, the search box's text, a header click's sort, the combo's choice, a
//! button's click, Escape's reject and the title bar's close. That close runs the dialog's
//! closeEvent, whose keep-changes question reaches the shell as any exec'd QMessageBox does, or,
//! under StudioQMessageBoxDialogManagerMigration, as a DialogManager dialog whose answer
//! (0x084b0b10) closes it later. Every way out hides it: accept (0x084b73b0), the answer and an
//! unchanged closeEvent end in QWidget::close, reject in QDialog::done. The hide's HideToParent
//! ends the shell's window.
use crate::{luau, qt, trace::line};
use core::ffi::{CStr, c_void};
use renium_ipc::{Message, PluginInputEvent};
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::collections::BTreeSet;
use std::mem::transmute_copy;
use std::ptr::null_mut;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

pub const CLASS: &CStr = c"RobloxInputConfigDialog";
const W5: &str = "Qt5Widgets.dll";
const CORE: &str = "Qt5Core.dll";
const GUI: &str = "Qt5Gui.dll";
/// Qt::WA_WState_Visible and WA_WState_Hidden, as QWidget::show sets them: the toggle in
/// ShortcutHelpAction hides a visible dialog and shows one that is not.
const VISIBLE: i32 = 15;
const HIDDEN: i32 = 16;

/// The dialog while the shell shows it, the QSettings key of its geometry and the geometry the
/// shell sent with its last closing input.
static OPEN: Mutex<Option<(qt::Tracked, String, Option<Json>)>> = Mutex::new(None);
/// The shell's geometry of the dialog when it last closed: Studio shows the kept dialog again
/// where it was left and writes its geometry only in its destructor (0x084b72a0).
static HELD: Mutex<Option<(String, Json)>> = Mutex::new(None);
/// The dialog whose destroyed signal reaches this module.
static CONNECTED: AtomicUsize = AtomicUsize::new(0);
/// The icons the shell holds, by QIcon::cacheKey.
static SENT: Mutex<BTreeSet<i64>> = Mutex::new(BTreeSet::new());

type Variant = [usize; 2];
/// Room for a QPixmap or a QImage (32 bytes each).
type Value = [usize; 8];

/// QModelIndex.
#[repr(C)]
#[derive(Clone, Copy)]
struct Index {
    row: i32,
    column: i32,
    id: usize,
    model: usize,
}

const ROOT: Index = Index {
    row: -1,
    column: -1,
    id: 0,
    model: 0,
};

/// Virtual `i` of the live object `obj`.
///
/// # Safety
/// `T` is that virtual's signature.
unsafe fn virtual_fn<T>(obj: usize, i: usize) -> T {
    // SAFETY: caller contract; a live object's vtable.
    unsafe { transmute_copy(&*(*(obj as *const *const usize)).add(i)) }
}

/// The first descendant of `w` of the Qt5Widgets class `class`.
fn child(w: usize, class: &str) -> Result<usize, String> {
    (qt::children(w, class, None)?.first().copied()).ok_or_else(|| format!("no {class}"))
}

/// The text of the QString a function returns through its hidden slot.
fn text_of(get: impl FnOnce(*mut *mut c_void)) -> String {
    let mut s = null_mut();
    get(&mut s);
    // SAFETY: `s` is the returned QString, borrowed for its text and then dropped.
    unsafe {
        let text = qt::borrowed(&s as *const _ as *const c_void);
        qt::drop_string(s);
        text
    }
}

/// QAbstractItemModel's index, rowCount, columnCount, data and headerData: its virtuals 11,
/// 14, 15, 17 and 19, after QObject's eleven, as every model overrides or inherits them.
struct Model(usize);

type MapIndex = extern "C-unwind" fn(usize, &mut Index, &Index) -> *mut Index;

impl Model {
    fn of(table: usize) -> Result<Self, String> {
        let model: extern "C-unwind" fn(usize) -> usize = qt::bind_dyn(
            W5,
            "?model@QAbstractItemView@@QEBAPEAVQAbstractItemModel@@XZ",
        )?;
        Ok(Self(model(table)))
    }

    fn index(&self, row: i32, column: i32) -> Index {
        let mut i = ROOT;
        // SAFETY: QAbstractItemModel::index of a live model.
        unsafe {
            virtual_fn::<
                extern "C-unwind" fn(usize, *mut Index, i32, i32, *const Index) -> *mut Index,
            >(self.0, 11)(self.0, &mut i, row, column, &ROOT)
        };
        i
    }

    /// Resolve against the live sort, which can change between the press
    /// and its delivery, or during commitData when sorted by shortcut.
    fn shortcut_index(&self, row: i32, source: Option<i32>) -> Result<Index, String> {
        let Some(source) = source else {
            return Ok(self.index(row, 1));
        };
        if !qt::inherits(self.0, c"QSortFilterProxyModel") {
            return Err("shortcut proxy changed".into());
        }
        let get: extern "C-unwind" fn(usize) -> usize = qt::bind_dyn(
            CORE,
            "?sourceModel@QAbstractProxyModel@@QEBAPEAVQAbstractItemModel@@XZ",
        )?;
        let map: MapIndex = qt::bind_dyn(
            CORE,
            "?mapFromSource@QSortFilterProxyModel@@UEBA?AVQModelIndex@@AEBV2@@Z",
        )?;
        let model = Model(get(self.0));
        if model.0 == 0 || !(0..model.count(14)).contains(&source) {
            return Err("shortcut source row no longer exists".into());
        }
        let mut i = ROOT;
        map(self.0, &mut i, &model.index(source, 1));
        Ok(i)
    }

    fn count(&self, i: usize) -> i32 {
        // SAFETY: rowCount or columnCount of a live model.
        unsafe {
            virtual_fn::<extern "C-unwind" fn(usize, *const Index) -> i32>(self.0, i)(self.0, &ROOT)
        }
    }

    /// `data(index(row, column), role)`, into a QVariant the caller drops.
    fn data(&self, row: i32, column: i32, role: i32) -> Variant {
        let (mut v, i) = ([0; 2], self.index(row, column));
        // SAFETY: QAbstractItemModel::data of a live model.
        unsafe {
            virtual_fn::<extern "C-unwind" fn(usize, *mut Variant, *const Index, i32) -> *mut Variant>(
                self.0, 17,
            )(self.0, &mut v, &i, role)
        };
        v
    }

    /// `headerData(section, orientation, role)` (1 horizontal, 2 vertical), into a QVariant the
    /// caller drops.
    fn header(&self, section: i32, orientation: i32, role: i32) -> Variant {
        let mut v = [0; 2];
        // SAFETY: QAbstractItemModel::headerData of a live model.
        unsafe {
            virtual_fn::<extern "C-unwind" fn(usize, *mut Variant, i32, i32, i32) -> *mut Variant>(
                self.0, 19,
            )(self.0, &mut v, section, orientation, role)
        };
        v
    }
}

struct Variants {
    to_string: unsafe extern "C-unwind" fn(*const Variant, *mut *mut c_void) -> *mut *mut c_void,
    user_type: unsafe extern "C-unwind" fn(*const Variant) -> i32,
    to_int: unsafe extern "C-unwind" fn(*const Variant, *mut bool) -> i32,
    data: unsafe extern "C-unwind" fn(*const Variant) -> *const c_void,
    drop: unsafe extern "C-unwind" fn(*mut Variant),
}

impl Variants {
    fn new() -> Result<Self, String> {
        Ok(Self {
            to_string: qt::bind_dyn(CORE, "?toString@QVariant@@QEBA?AVQString@@XZ")?,
            user_type: qt::bind_dyn(CORE, "?userType@QVariant@@QEBAHXZ")?,
            to_int: qt::bind_dyn(CORE, "?toInt@QVariant@@QEBAHPEA_N@Z")?,
            data: qt::bind_dyn(CORE, "?constData@QVariant@@QEBAPEBXXZ")?,
            drop: qt::bind_dyn(CORE, "??1QVariant@@QEAA@XZ")?,
        })
    }

    /// The variant's text, dropping it.
    fn text(&self, mut v: Variant) -> String {
        // SAFETY: a live QVariant, destroyed after its text is read.
        unsafe {
            let text = text_of(|s| {
                (self.to_string)(&v, s);
            });
            (self.drop)(&mut v);
            text
        }
    }
}

/// QMetaType's QIcon and QPixmap.
const ICON: i32 = 69;
const PIXMAP: i32 = 65;

/// A live QPixmap's size and its rows of BGRA, unpremultiplied.
pub(crate) fn pixels(pixmap: *const c_void) -> Result<([i32; 2], Vec<u8>), String> {
    let to_image: unsafe extern "C-unwind" fn(*const c_void, *mut Value) -> *mut c_void =
        qt::bind_dyn(GUI, "?toImage@QPixmap@@QEBA?AVQImage@@XZ")?;
    let convert: unsafe extern "C-unwind" fn(*const Value, *mut Value, i32, i32) -> *mut c_void =
        qt::bind_dyn(
            GUI,
            "?convertToFormat_helper@QImage@@IEBA?AV1@W4Format@1@V?$QFlags@W4ImageConversionFlag@Qt@@@@@Z",
        )?;
    let bits: unsafe extern "C-unwind" fn(*const Value) -> *const u8 =
        qt::bind_dyn(GUI, "?constBits@QImage@@QEBAPEBEXZ")?;
    let stride: unsafe extern "C-unwind" fn(*const Value) -> i32 =
        qt::bind_dyn(GUI, "?bytesPerLine@QImage@@QEBAHXZ")?;
    let width: unsafe extern "C-unwind" fn(*const Value) -> i32 =
        qt::bind_dyn(GUI, "?width@QImage@@QEBAHXZ")?;
    let height: unsafe extern "C-unwind" fn(*const Value) -> i32 =
        qt::bind_dyn(GUI, "?height@QImage@@QEBAHXZ")?;
    let drop_image: unsafe extern "C-unwind" fn(*mut Value) =
        qt::bind_dyn(GUI, "??1QImage@@UEAA@XZ")?;
    // SAFETY: Qt5Gui's members on the pixmap and on value objects of their size, each destroyed
    // after use.
    unsafe {
        let (mut image, mut argb) = ([0; 8], [0; 8]);
        to_image(pixmap, &mut image);
        // QImage::Format_ARGB32: BGRA bytes, unpremultiplied.
        convert(&image, &mut argb, 5, 0);
        let (w, h, line) = (width(&argb), height(&argb), stride(&argb) as usize);
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        let data = bits(&argb);
        for y in 0..h as usize {
            out.extend_from_slice(std::slice::from_raw_parts(
                data.add(y * line),
                w as usize * 4,
            ));
        }
        drop_image(&mut argb);
        drop_image(&mut image);
        Ok(([w, h], out))
    }
}

/// The decoration of a Name cell as the view paints it at the screen's scale: the QIcon or
/// QPixmap DecorationRole holds, at the view's 16 px icon size, as BGRA rows, keyed by its
/// cacheKey; key 0 when it paints nothing (the model's transparent pixmap for an action
/// without an icon), and no pixels when the shell holds them.
fn decoration(v: &Variants, mut d: Variant, px: i32) -> Result<(i64, Option<Json>), String> {
    let pixmap_of: unsafe extern "C-unwind" fn(
        *const c_void,
        *mut Value,
        *const [i32; 2],
        i32,
        i32,
    ) -> *mut c_void = qt::bind_dyn(
        GUI,
        "?pixmap@QIcon@@QEBA?AVQPixmap@@AEBVQSize@@W4Mode@1@W4State@1@@Z",
    )?;
    let icon_key: unsafe extern "C-unwind" fn(*const c_void) -> i64 =
        qt::bind_dyn(GUI, "?cacheKey@QIcon@@QEBA_JXZ")?;
    let pixmap_key: unsafe extern "C-unwind" fn(*const c_void) -> i64 =
        qt::bind_dyn(GUI, "?cacheKey@QPixmap@@QEBA_JXZ")?;
    let drop_pixmap: unsafe extern "C-unwind" fn(*mut Value) =
        qt::bind_dyn(GUI, "??1QPixmap@@UEAA@XZ")?;
    // SAFETY: Qt5Gui's members on the variant's own QIcon or QPixmap and on value objects of
    // their size, each destroyed after use.
    unsafe {
        let kind = (v.user_type)(&d);
        let held = (v.data)(&d);
        let key = match kind {
            ICON => icon_key(held),
            PIXMAP => pixmap_key(held),
            _ => 0,
        };
        if key == 0 || SENT.lock().unwrap().contains(&key) {
            (v.drop)(&mut d);
            return Ok((key, None));
        }
        let mut pixmap = [0; 8];
        let source = match kind {
            ICON => {
                // QIcon::Normal, QIcon::Off.
                pixmap_of(held, &mut pixmap, &[px, px], 0, 1);
                pixmap.as_ptr().cast()
            }
            _ => held,
        };
        let read = pixels(source);
        if kind == ICON {
            drop_pixmap(&mut pixmap);
        }
        (v.drop)(&mut d);
        let ([w, h], out) = read?;
        if out.chunks(4).all(|p| p[3] == 0) {
            return Ok((0, None));
        }
        use std::fmt::Write as _;
        let mut hex = String::with_capacity(out.len() * 2);
        for b in out {
            let _ = write!(hex, "{b:02x}");
        }
        Ok((key, Some(json!([w, h, hex]))))
    }
}

unsafe fn horizontal_header(table: usize) -> Result<usize, String> {
    let header: unsafe extern "C-unwind" fn(usize) -> usize =
        qt::bind_dyn(W5, "?horizontalHeader@QTableView@@QEBAPEAVQHeaderView@@XZ")?;
    // SAFETY: the dialog's live QTableView on the main thread.
    Ok(unsafe { header(table) })
}

unsafe fn vertical_header(table: usize) -> Result<usize, String> {
    let header: unsafe extern "C-unwind" fn(usize) -> usize =
        qt::bind_dyn(W5, "?verticalHeader@QTableView@@QEBAPEAVQHeaderView@@XZ")?;
    // SAFETY: the dialog's live QTableView on the main thread.
    Ok(unsafe { header(table) })
}

/// What the shell draws: the dialog's texts, its model's rows in the view's sort, the icons
/// the shell does not hold yet, the combo and the buttons.
fn state(w: usize) -> Result<(Json, Vec<(i64, Json)>), String> {
    let v = Variants::new()?;
    let visible_to: unsafe extern "C-unwind" fn(usize, usize) -> bool =
        qt::bind_dyn(W5, "?isVisibleTo@QWidget@@QEBA_NPEBV1@@Z")?;
    type Size = unsafe extern "C-unwind" fn(usize, *mut [i32; 2]) -> *mut [i32; 2];
    let min: Size = qt::bind_dyn(W5, "?minimumSize@QWidget@@QEBA?AVQSize@@XZ")?;
    let max: Size = qt::bind_dyn(W5, "?maximumSize@QWidget@@QEBA?AVQSize@@XZ")?;
    let section: unsafe extern "C-unwind" fn(usize) -> i32 =
        qt::bind_dyn(W5, "?sortIndicatorSection@QHeaderView@@QEBAHXZ")?;
    let order: unsafe extern "C-unwind" fn(usize) -> i32 = qt::bind_dyn(
        W5,
        "?sortIndicatorOrder@QHeaderView@@QEBA?AW4SortOrder@Qt@@XZ",
    )?;
    let indicated: unsafe extern "C-unwind" fn(usize) -> bool =
        qt::bind_dyn(W5, "?isSortIndicatorShown@QHeaderView@@QEBA_NXZ")?;
    let default_size: unsafe extern "C-unwind" fn(usize) -> i32 =
        qt::bind_dyn(W5, "?defaultSectionSize@QHeaderView@@QEBAHXZ")?;
    let smallest: unsafe extern "C-unwind" fn(usize) -> i32 =
        qt::bind_dyn(W5, "?minimumSectionSize@QHeaderView@@QEBAHXZ")?;
    let largest: unsafe extern "C-unwind" fn(usize) -> i32 =
        qt::bind_dyn(W5, "?maximumSectionSize@QHeaderView@@QEBAHXZ")?;
    let mode: unsafe extern "C-unwind" fn(usize, i32) -> i32 = qt::bind_dyn(
        W5,
        "?sectionResizeMode@QHeaderView@@QEBA?AW4ResizeMode@1@H@Z",
    )?;
    let style: unsafe extern "C-unwind" fn(usize) -> usize =
        qt::bind_dyn(W5, "?style@QWidget@@QEBAPEAVQStyle@@XZ")?;
    let count: unsafe extern "C-unwind" fn(usize) -> i32 =
        qt::bind_dyn(W5, "?count@QComboBox@@QEBAHXZ")?;
    let item: unsafe extern "C-unwind" fn(usize, *mut *mut c_void, i32) -> *mut *mut c_void =
        qt::bind_dyn(W5, "?itemText@QComboBox@@QEBA?AVQString@@H@Z")?;
    let current: unsafe extern "C-unwind" fn(usize) -> i32 =
        qt::bind_dyn(W5, "?currentIndex@QComboBox@@QEBAHXZ")?;
    let layout: unsafe extern "C-unwind" fn(usize) -> usize =
        qt::bind_dyn(W5, "?layout@QWidget@@QEBAPEAVQLayout@@XZ")?;
    let spacing: unsafe extern "C-unwind" fn(usize) -> i32 =
        qt::bind_dyn(W5, "?spacing@QBoxLayout@@QEBAHXZ")?;
    let geometry: unsafe extern "C-unwind" fn(usize, *mut [i32; 4]) -> *mut [i32; 4] =
        qt::bind_dyn(W5, "?frameGeometry@QWidget@@QEBA?AVQRect@@XZ")?;
    let margins: unsafe extern "C-unwind" fn(usize, *mut [i32; 4]) -> *mut [i32; 4] =
        qt::bind_dyn(W5, "?contentsMargins@QWidget@@QEBA?AVQMargins@@XZ")?;
    let table = child(w, "QTableView")?;
    let combo = child(w, "QComboBox")?;
    let label = child(w, "QLabel")?;
    let groups = qt::children(w, "QGroupBox", None)?;
    let text = "?text@QLabel@@QEBA?AVQString@@XZ";
    let edit = child(w, "QLineEdit")?;
    let dpi = unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForSystem() } as i32;
    // SAFETY: const members of the dialog's live widgets on the main thread.
    unsafe {
        let model = Model::of(table)?;
        // RobloxKeyboardConfigWidget installs a QSortFilterProxyModel
        // (0x7609229..0x760927b). ShortcutsModel::headerData returns an
        // invalid QVariant for vertical headers (0x7608e28), so their
        // labels cannot identify actions after a sort or filter.
        let map: MapIndex = qt::bind_dyn(
            CORE,
            "?mapToSource@QSortFilterProxyModel@@UEBA?AVQModelIndex@@AEBV2@@Z",
        )?;
        let proxy = qt::inherits(model.0, c"QSortFilterProxyModel");
        let mut sources = Vec::new();
        let (h, vh) = (horizontal_header(table)?, vertical_header(table)?);
        // QHeaderView::sectionHandleAt (0x24245d..0x242479) calls QStyle
        // virtual 27, pixelMetric(PM_HeaderGripMargin, nullptr, this).
        let style = style(h);
        let metric: extern "C-unwind" fn(usize, i32, usize, usize) -> i32 = virtual_fn(style, 27);
        let grip = metric(style, 0x30, 0, h);
        // QTableView::updateGeometries (Qt5Widgets 0x27bb4f..0x27bbd5)
        // bounds each header's cached sizeHint by its widget limits. QSize
        // is returned through a hidden slot, as for the Mouse group's label.
        let hint = |widget, axis: usize| {
            let read = |f: Size| {
                let mut out = [0; 2];
                f(widget, &mut out);
                out[axis]
            };
            read(virtual_fn(widget, 12)).max(read(min)).min(read(max))
        };
        let extent = |header, axis| {
            if visible_to(header, table) {
                hint(header, axis)
            } else {
                0
            }
        };
        let columns = model.count(15);
        let mut icons = Vec::new();
        let mut rows = Vec::new();
        for r in 0..model.count(14) {
            let (key, pixels) = decoration(&v, model.data(r, 0, 1), (16 * dpi + 48) / 96)?;
            if let Some(p) = pixels {
                icons.push((key, p));
            }
            if proxy {
                let mut source = ROOT;
                map(model.0, &mut source, &model.index(r, 1));
                sources.push(source.row);
            }
            let texts: Vec<_> = (0..columns).map(|c| v.text(model.data(r, c, 0))).collect();
            rows.push(json!([key, v.text(model.header(r, 2, 0)), texts]));
        }
        let (mut rect, mut margin) = ([0; 4], [0; 4]);
        geometry(w, &mut rect);
        margins(label, &mut margin);
        // The search edit has ClickFocus. Walk from it in the actual widget
        // chain, which includes the button box's QWidget::setTabOrder changes.
        let pushes = crate::message_box::pushes(w)?;
        let next: unsafe extern "C-unwind" fn(usize) -> usize =
            qt::bind_dyn(W5, "?nextInFocusChain@QWidget@@QEBAPEAV1@XZ")?;
        let policy: unsafe extern "C-unwind" fn(usize) -> i32 =
            qt::bind_dyn(W5, "?focusPolicy@QWidget@@QEBA?AW4FocusPolicy@Qt@@XZ")?;
        let enabled_to: unsafe extern "C-unwind" fn(usize, usize) -> bool =
            qt::bind_dyn(W5, "?isEnabledTo@QWidget@@QEBA_NPEBV1@@Z")?;
        let mut tab_order = Vec::new();
        let mut widget = next(edit);
        while widget != edit {
            if policy(widget) & 1 != 0 && enabled_to(widget, w) && visible_to(widget, w) {
                if widget == table {
                    tab_order.push(json!("Table"));
                } else if widget == combo {
                    tab_order.push(json!("Combo"));
                } else if let Some((code, _, _)) = pushes.iter().find(|p| p.1 == widget) {
                    tab_order.push(json!({"Button": code}));
                }
            }
            widget = next(widget);
        }
        let buttons = pushes
            .into_iter()
            .map(|(code, b, default)| {
                let label = qt::string_of(b, "?text@QAbstractButton@@QEBA?AVQString@@XZ")?;
                Ok(json!([code, label, default]))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let state = json!({
            "title": qt::window_title(w)?,
            // QRect: left, top, right, bottom; the constructor's resize when nothing restored.
            "size": [rect[2] - rect[0] + 1, rect[3] - rect[1] + 1],
            "spacing": spacing(layout(w)),
            "tab_order": tab_order,
            "groups": (groups.iter())
                .map(|&g| qt::string_of(g, "?title@QGroupBox@@QEBA?AVQString@@XZ"))
                .collect::<Result<Vec<_>, _>>()?,
            "placeholder": qt::string_of(edit, "?placeholderText@QLineEdit@@QEBA?AVQString@@XZ")?,
            "search": qt::string_of(edit, "?text@QLineEdit@@QEBA?AVQString@@XZ")?,
            "label": qt::string_of(label, text)?,
            "label_min": hint(label, 0),
            // QMargins: left, top, right, bottom, as the constructor sets them.
            "label_margins": margin,
            "combo": (0..count(combo))
                .map(|i| text_of(|s| {
                    item(combo, s, i);
                }))
                .collect::<Vec<_>>(),
            "current": current(combo),
            "interval": qt::keyboard_interval(),
            "buttons": buttons,
            "columns": (0..columns).map(|c| v.text(model.header(c, 1, 0))).collect::<Vec<_>>(),
            "section": default_size(h),
            "vertical": [default_size(vh), smallest(vh), largest(vh),
                if !rows.is_empty() && mode(vh, 0) == 0 { metric(style, 0x30, 0, vh) } else { 0 }],
            "limits": [smallest(h), largest(h)],
            "grips": (0..columns).map(|c| if mode(h, c) == 0 { grip } else { 0 }).collect::<Vec<_>>(),
            "headers": [extent(vh, 0), extent(h, 1)],
            "sort": [section(h), order(h), indicated(h)],
            "sources": sources,
            "rows": rows,
        });
        Ok((state, icons))
    }
}

/// Send the state, after the icons it names that the shell does not hold, in frames of a few
/// hundred kilobytes.
fn send(w: usize, opened: Option<Json>) -> Result<(), String> {
    let (mut state, icons) = state(w)?;
    line(format_args!(
        "input config: {} rows, sort {}, search {}, combo {}, {} icons",
        state["rows"].as_array().map_or(0, Vec::len),
        state["sort"],
        state["search"],
        state["current"],
        icons.len()
    ));
    if let Some(g) = opened {
        state["geometry"] = g;
    }
    let mut sent = SENT.lock().unwrap();
    let mut batch = serde_json::Map::new();
    let mut size = 0;
    for (key, pixels) in icons {
        if key != 0 && !sent.insert(key) {
            continue;
        }
        size += pixels[2].as_str().map_or(0, str::len);
        batch.insert(key.to_string(), pixels);
        if size > 256 << 10 {
            reply(&json!({ "icons": std::mem::take(&mut batch) }));
            size = 0;
        }
    }
    if !batch.is_empty() {
        reply(&json!({ "icons": batch }));
    }
    drop(sent);
    reply(&state);
    Ok(())
}

fn reply(state: &Json) {
    luau::reply(0, Message::InputConfig(&state.to_string()));
}

/// `QWidget::setAttribute(attribute, on)` of the dialog. Main thread.
fn set(w: usize, attribute: i32, on: bool) -> Result<(), String> {
    let set: unsafe extern "C-unwind" fn(usize, i32, bool) =
        qt::bind_dyn(W5, "?setAttribute@QWidget@@QEAAXW4WidgetAttribute@Qt@@_N@Z")?;
    // SAFETY: the live dialog on the main thread.
    unsafe { set(w, attribute, on) };
    Ok(())
}

/// The state that `QWidget::show` or hide leaves, without a native window. Main thread.
pub fn set_shown(w: usize, shown: bool) -> Result<(), String> {
    if shown {
        set(w, HIDDEN, false)?;
    }
    set(w, VISIBLE, shown)
}

/// The dialog's `QWidget::show`: the shell shows it instead. Main thread.
pub fn open(w: usize) -> Result<(), String> {
    let key = format!("{}/Geometry", qt::window_title(w)?);
    if CONNECTED.swap(w, Relaxed) != w {
        let object = "?staticMetaObject@QObject@@2UQMetaObject@@B";
        qt::connect(
            w,
            CORE,
            "?destroyed@QObject@@QEAAXPEAV1@@Z",
            object,
            destroyed,
        )?;
    }
    set_shown(w, true)?;
    // Where it was left, else the stored geometry the constructor's restoreGeometry read.
    let held = HELD.lock().unwrap().clone().filter(|h| h.0 == key);
    let geometry = match held {
        Some((_, g)) => g,
        // SAFETY: QSettings on the main thread.
        None => json!(
            unsafe { qt::settings(std::slice::from_ref(&key), &[]) }?
                .first()
                .map(|s| &s.1)
        ),
    };
    *OPEN.lock().unwrap() = Some((qt::track(w)?, key, None));
    SENT.lock().unwrap().clear();
    line(format_args!(
        "input config: {} shown by the shell",
        qt::class_name(w)?
    ));
    send(w, Some(geometry))
}

/// An input from the shell, applied to the dialog's widget on the main thread.
pub fn request(request: u64, body: &str) -> Result<(), String> {
    let v: Json = serde_json::from_str(body).map_err(|e| e.to_string())?;
    qt::on_main(move || {
        if v["quickActions"] == true {
            let actions = qt::quick_actions().unwrap_or_else(|e| {
                line(format_args!("quick open: {e}"));
                Vec::new()
            });
            // Other InputConfig events are unsolicited (request 0).
            luau::reply(
                request,
                Message::InputConfig(&serde_json::to_string(&actions).unwrap()),
            );
        } else if let Err(e) = input(&v) {
            line(format_args!("input config: {v} failed: {e}"));
        }
    })
}

/// ShortcutDelegate owns the edit role (ShortcutData) and resolves conflicts when the view
/// commits it. Keep the editor on the model index until the shell accepts or cancels the edit.
fn shortcut(table: usize, row: i32, v: &Json) -> Result<(), String> {
    let model = Model::of(table)?;
    let source = v["source"].as_i64().map(|n| n as i32);
    let mut index = model.shortcut_index(row, source)?;
    if index.row < 0 {
        return Err("no shortcut at this row".into());
    }
    type Edit = extern "C-unwind" fn(usize, &Index);
    let widget: extern "C-unwind" fn(usize, &Index) -> usize = qt::bind_dyn(
        W5,
        "?indexWidget@QAbstractItemView@@QEBAPEAVQWidget@@AEBVQModelIndex@@@Z",
    )?;
    if v["begin"] == true {
        qt::bind_dyn::<Edit>(
            W5,
            "?openPersistentEditor@QAbstractItemView@@QEAAXAEBVQModelIndex@@@Z",
        )?(table, &index);
    }
    let editor = widget(table, &index);
    if editor == 0 || qt::class_name(editor)? != "KeySequenceEdit" {
        return Err("ShortcutDelegate did not open KeySequenceEdit".into());
    }
    if v["menu"] == true {
        // QWidgetWindow sends the keyboard context event at ImCursorRectangle.center().
        let rect: unsafe extern "C-unwind" fn(usize, *mut [i32; 4]) -> *mut [i32; 4] =
            qt::bind_dyn(W5, "?cursorRect@QLineEdit@@IEBA?AVQRect@@XZ")?;
        let mut r = [0; 4];
        // SAFETY: a live KeySequenceEdit's line edit and a QRect return slot.
        unsafe { rect(child(editor, "QLineEdit")?, &mut r) };
        reply(
            &json!({"editing": index.row, "source": source, "menu": [(r[0] + r[2]) / 2, (r[1] + r[3]) / 2]}),
        );
        return Ok(());
    }
    if let Some(commit) = v["commit"].as_bool() {
        if commit {
            let delegate: extern "C-unwind" fn(usize, i32) -> usize = qt::bind_dyn(
                W5,
                "?itemDelegateForColumn@QAbstractItemView@@QEBAPEAVQAbstractItemDelegate@@H@Z",
            )?;
            let save: extern "C-unwind" fn(usize, usize) = qt::bind_dyn(
                W5,
                "?commitData@QAbstractItemDelegate@@QEAAXPEAVQWidget@@@Z",
            )?;
            let delegate = delegate(table, 1);
            if delegate == 0 {
                return Err("no shortcut delegate".into());
            }
            save(delegate, editor);
            index = model.shortcut_index(row, source)?;
            if index.row < 0 {
                return Ok(());
            }
        }
        qt::bind_dyn::<Edit>(
            W5,
            "?closePersistentEditor@QAbstractItemView@@QEAAXAEBVQModelIndex@@@Z",
        )?(table, &index);
        return Ok(());
    }
    // SAFETY: QObject::metaObject of the live KeySequenceEdit on the main thread.
    let meta = unsafe { virtual_fn::<extern "C-unwind" fn(usize) -> usize>(editor, 0)(editor) };
    if v["clear"] == true {
        let slot: extern "C-unwind" fn(usize, *const i8) -> i32 =
            qt::bind_dyn(CORE, "?indexOfSlot@QMetaObject@@QEBAHPEBD@Z")?;
        let invoke: extern "C-unwind" fn(usize, i32, i32, *mut *mut c_void) -> i32 = qt::bind_dyn(
            CORE,
            "?metacall@QMetaObject@@SAHPEAVQObject@@W4Call@1@HPEAPEAX@Z",
        )?;
        let i = slot(meta, c"slotClearShortcut()".as_ptr());
        if i < 0 {
            return Err("no KeySequenceEdit clear slot".into());
        }
        invoke(editor, 0, i, &mut null_mut());
    } else if let Some(key) = v.get("key") {
        let event = PluginInputEvent::deserialize(key).map_err(|e| e.to_string())?;
        if matches!(event, PluginInputEvent::Key { .. }) {
            crate::plugins::input(editor, event, v["text"].as_str().unwrap_or_default())?;
        }
    }
    let text = qt::string_of(
        child(editor, "QLineEdit")?,
        "?text@QLineEdit@@QEBA?AVQString@@XZ",
    )?;
    let clear = qt::tr(
        meta,
        c"Studio.App.RobloxKeyboardConfig.ClearShortcut".as_ptr(),
        None,
    )?;
    reply(&json!({"editing": index.row, "source": source, "text": text, "clear": clear}));
    Ok(())
}

/// Read on the next Qt turn so the dialog's current accept/reject has completed.
pub fn bindings() {
    if let Err(e) = qt::on_main(|| match qt::shortcut_overrides() {
        Ok(keys) => reply(&json!(keys)),
        Err(e) => line(format_args!("input config: bindings: {e}")),
    }) {
        line(format_args!("input config: bindings: {e}"));
    }
}

fn input(v: &Json) -> Result<(), String> {
    let w = match OPEN.lock().unwrap().as_mut() {
        Some(open) => {
            if let Some(g) = v.get("geometry") {
                open.2 = Some(g.clone());
            }
            open.0.live()
        }
        None => None,
    };
    let Some(w) = w else {
        reply(&json!({ "closed": true }));
        return Ok(());
    };
    if let Some(row) = v["shortcut"].as_i64() {
        shortcut(child(w, "QTableView")?, row as i32, v)?;
        if !v["commit"].is_boolean() {
            return Ok(());
        }
    }
    // SAFETY: the dialog's live widgets on the main thread. The two
    // size hints use Qt's exported read-only members, only on double-click.
    unsafe {
        if let Some(i) = v["fit"].as_i64() {
            let table = child(w, "QTableView")?;
            let i = i as i32;
            let row = v["row"] == true;
            if (0..Model::of(table)?.count(if row { 14 } else { 15 })).contains(&i) {
                let (header, method) = if row {
                    (
                        vertical_header(table)?,
                        "?sizeHintForRow@QTableView@@MEBAHH@Z",
                    )
                } else {
                    (
                        horizontal_header(table)?,
                        "?sizeHintForColumn@QTableView@@MEBAHH@Z",
                    )
                };
                let cells: unsafe extern "C-unwind" fn(usize, i32) -> i32 =
                    qt::bind_dyn(W5, method)?;
                let title: unsafe extern "C-unwind" fn(usize, i32) -> i32 =
                    qt::bind_dyn(W5, "?sectionSizeHint@QHeaderView@@QEBAHH@Z")?;
                reply(&json!({"fit": [i, cells(table, i), title(header, i)], "row": row}));
            }
            return Ok(());
        }
        if let Some(text) = v["search"].as_str() {
            let set: unsafe extern "C-unwind" fn(usize, *const c_void) =
                qt::bind_dyn(W5, "?setText@QLineEdit@@QEAAXAEBVQString@@@Z")?;
            let edit = child(w, "QLineEdit")?;
            qt::with_string(text, |s| set(edit, s))?;
        }
        if let Some(section) = v["sort"].as_i64() {
            sort(child(w, "QTableView")?, section as i32)?;
        }
        if let Some(i) = v["combo"].as_i64() {
            let set: unsafe extern "C-unwind" fn(usize, i32) =
                qt::bind_dyn(W5, "?setCurrentIndex@QComboBox@@QEAAXH@Z")?;
            set(child(w, "QComboBox")?, i as i32);
        }
        if let Some(code) = v["click"].as_u64() {
            let click: unsafe extern "C-unwind" fn(usize) =
                qt::bind_dyn(W5, "?click@QAbstractButton@@QEAAXXZ")?;
            let pushes = crate::message_box::pushes(w)?;
            let b = pushes.iter().find(|p| u64::from(p.0) == code);
            click(b.ok_or_else(|| format!("no button {code:#x}"))?.1);
        }
        if v["reject"] == true {
            virtual_fn::<extern "C-unwind" fn(usize)>(w, 49)(w);
        }
        if v["close"] == true {
            let close: unsafe extern "C-unwind" fn(usize) -> bool =
                qt::bind_dyn(W5, "?close@QWidget@@QEAA_NXZ")?;
            // Ignored: the question went to DialogManager, whose Lua side runs on the steps.
            if !close(w) {
                crate::frame::hold(crate::plugins::SETTLE_MS);
            }
        }
    }
    // Unless the input closed it.
    if OPEN.lock().unwrap().as_ref().is_some_and(|o| o.0.is(w)) {
        send(w, None)?;
    }
    Ok(())
}

/// A widget's HideToParent: the shown dialog's ends the shell's window and holds its geometry.
/// Main thread.
pub fn hidden(w: usize) {
    let Some((_, key, geometry)) = OPEN.lock().unwrap().take_if(|o| o.0.is(w)) else {
        return;
    };
    // QWidget::hide leaves a widget without a native window marked visible.
    if let Err(e) = set_shown(w, false) {
        line(format_args!("input config: {e}"));
    }
    if let Some(g) = geometry.filter(Json::is_array) {
        *HELD.lock().unwrap() = Some((key, g));
    }
    line(format_args!("input config: closed"));
    reply(&json!({ "closed": true }));
    bindings();
}

/// QObject::destroyed: the destructor has written the hidden dialog's geometry; the shell's,
/// where the dialog was left, replaces it. Main thread.
fn destroyed(_: usize) {
    CONNECTED.store(0, Relaxed);
    if let Some(held) = HELD.lock().unwrap().take() {
        // SAFETY: QSettings on the main thread.
        if let Err(e) = unsafe { qt::settings(&[], &[held]) } {
            line(format_args!("input config: geometry {e}"));
        }
    }
    line(format_args!("input config: destroyed"));
}

/// A header click, as QHeaderView's flipSortIndicator answers it: the sorted section flips
/// its order; another starts at its InitialSortOrderRole, else ascending. The view sorts on
/// the indicator's change.
unsafe fn sort(table: usize, section: i32) -> Result<(), String> {
    let v = Variants::new()?;
    let current: unsafe extern "C-unwind" fn(usize) -> i32 =
        qt::bind_dyn(W5, "?sortIndicatorSection@QHeaderView@@QEBAHXZ")?;
    let order: unsafe extern "C-unwind" fn(usize) -> i32 = qt::bind_dyn(
        W5,
        "?sortIndicatorOrder@QHeaderView@@QEBA?AW4SortOrder@Qt@@XZ",
    )?;
    let set: unsafe extern "C-unwind" fn(usize, i32, i32) = qt::bind_dyn(
        W5,
        "?setSortIndicator@QHeaderView@@QEAAXHW4SortOrder@Qt@@@Z",
    )?;
    // SAFETY: caller contract: the dialog's live table on the main thread.
    unsafe {
        let h = horizontal_header(table)?;
        let next = if current(h) == section {
            1 - order(h)
        } else {
            // Qt::InitialSortOrderRole.
            let mut initial = Model::of(table)?.header(section, 1, 14);
            let given = (v.user_type)(&initial) != 0;
            let value = (v.to_int)(&initial, null_mut());
            (v.drop)(&mut initial);
            if given { value } else { 0 }
        };
        set(h, section, next);
    }
    Ok(())
}
