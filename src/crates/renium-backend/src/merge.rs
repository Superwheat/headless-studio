//! Studio's windows that take somebody else's text into a draft, MergeResolutionDialog
//! (0x07dc6230) and, above it, EditConflictResolutionDialog (0x07dd02f0), and VersionHistoryDialog
//! (0x674ceb0), the versions Roblox has of a script. The engine never shows them: the shell draws
//! what their widgets hold and sends each input back to its widget, so Studio's own code finds the
//! conflicts, merges, writes the draft and gets the versions.
use crate::{luau, qt, trace::line};
use core::ffi::{CStr, c_char, c_void};
use renium_ipc::Message;
use serde_json::{Map, Value as Json, json};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

const CORE: &str = "Qt5Core.dll";
const W5: &str = "Qt5Widgets.dll";
const GUI: &str = "Qt5Gui.dll";
const HISTORY: &CStr = c"VersionHistoryDialog";
const CLASSES: [&CStr; 3] = [
    c"MergeResolutionDialog",
    c"EditConflictResolutionDialog",
    HISTORY,
];

/// The open windows; the last one is on top.
static OPEN: Mutex<Vec<qt::Tracked>> = Mutex::new(Vec::new());
static TELLING: AtomicBool = AtomicBool::new(false);
static TOLD: Mutex<String> = Mutex::new(String::new());

pub fn ours(w: usize) -> bool {
    CLASSES.iter().any(|class| qt::inherits(w, class))
}

/// The window's `QWidget::show`. Its layouts show their widgets a moment later, and it writes its
/// text anew whenever something changes. Main thread.
pub fn open(w: usize) -> Result<(), String> {
    crate::input_config::set_shown(w, true)?;
    OPEN.lock().unwrap().push(qt::track(w)?);
    if qt::inherits(w, HISTORY) {
        // No signal tells when an answer of Roblox is in the window.
        std::thread::spawn(|| {
            while !OPEN.lock().unwrap().is_empty() {
                changed();
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        });
        return Ok(());
    }
    qt::connect(
        first(w, "QPlainTextEdit", None)?,
        W5,
        "?textChanged@QPlainTextEdit@@QEAAXXZ",
        "?staticMetaObject@QPlainTextEdit@@2UQMetaObject@@B",
        |_| changed(),
    )?;
    changed();
    Ok(())
}

/// Tells the shell once everything that changes now has changed.
fn changed() {
    if !TELLING.swap(true, Relaxed)
        && let Err(e) = qt::on_main(send)
    {
        line(format_args!("merge: {e}"));
    }
}

/// A widget's HideToParent. Without a native window it gets no hideEvent, where the merge window
/// deletes itself. Main thread.
pub fn hidden(w: usize) {
    let mut open = OPEN.lock().unwrap();
    let Some(at) = open.iter().position(|o| o.is(w)) else {
        return;
    };
    open.remove(at);
    let delete = "?deleteLater@QObject@@QEAAXXZ";
    if let Ok(delete) = qt::bind_dyn::<extern "C-unwind" fn(usize)>("Qt5Core.dll", delete) {
        delete(w);
    }
    changed();
}

/// An input from the shell for the window on top.
pub fn request(body: &str) -> Result<(), String> {
    let v: Json = serde_json::from_str(body).map_err(|e| e.to_string())?;
    qt::on_main(move || {
        if let Err(e) = input(&v) {
            line(format_args!("merge: {v} failed: {e}"));
        }
        changed();
    })
}

fn top() -> Option<usize> {
    let mut open = OPEN.lock().unwrap();
    open.retain(|w| w.live().is_some());
    open.last().and_then(qt::Tracked::live)
}

fn send() {
    TELLING.store(false, Relaxed);
    let state = |w| {
        if qt::inherits(w, HISTORY) {
            history(w)
        } else {
            state(w)
        }
    };
    let state = match top().map(state).transpose() {
        Ok(state) => json!(state).to_string(),
        Err(e) => return line(format_args!("merge: {e}")),
    };
    if std::mem::replace(&mut *TOLD.lock().unwrap(), state.clone()) != state {
        line(format_args!("merge: {state}"));
        luau::reply(0, Message::MergeDrafts(&state));
    }
}

fn first(w: usize, class: &str, name: Option<&str>) -> Result<usize, String> {
    (qt::children(w, class, name)?.first().copied()).ok_or_else(|| format!("no {class} {name:?}"))
}

fn input(v: &Json) -> Result<(), String> {
    let w = top().ok_or("no window")?;
    if let Some(name) = v["press"].as_str() {
        let press: extern "C-unwind" fn(usize) =
            qt::bind_dyn(W5, "?click@QAbstractButton@@QEAAXXZ")?;
        press(first(w, "QAbstractButton", Some(name))?);
    } else if let Some(button) = v["button"].as_u64() {
        let press: extern "C-unwind" fn(usize) =
            qt::bind_dyn(W5, "?click@QAbstractButton@@QEAAXXZ")?;
        let buttons = qt::children(w, "QPushButton", None)?;
        press(*buttons.get(button as usize).ok_or("no such button")?);
    } else if let Some(rows) = v["rows"].as_array() {
        let table = first(w, "QTableWidget", None)?;
        let clear: extern "C-unwind" fn(usize) =
            qt::bind_dyn(W5, "?clearSelection@QAbstractItemView@@QEAAXXZ")?;
        // QTableWidgetSelectionRange: top, left, bottom, right.
        let select: extern "C-unwind" fn(usize, &[i32; 4], bool) = qt::bind_dyn(
            W5,
            "?setRangeSelected@QTableWidget@@QEAAXAEBVQTableWidgetSelectionRange@@_N@Z",
        )?;
        let columns: extern "C-unwind" fn(usize) -> i32 =
            qt::bind_dyn(W5, "?columnCount@QTableWidget@@QEBAHXZ")?;
        clear(table);
        for row in rows.iter().filter_map(Json::as_i64) {
            select(
                table,
                &[row as i32, 0, row as i32, columns(table) - 1],
                true,
            );
        }
    } else if v["more"] == true {
        // The window does it itself when it is scrolled down.
        let index: extern "C-unwind" fn(usize, *const c_char) -> i32 =
            qt::bind_dyn(CORE, "?indexOfMethod@QMetaObject@@QEBAHPEBD@Z")?;
        let call: extern "C-unwind" fn(usize, i32, i32, *const usize) -> i32 = qt::bind_dyn(
            CORE,
            "?metacall@QMetaObject@@SAHPEAVQObject@@W4Call@1@HPEAPEAX@Z",
        )?;
        call(w, 0, index(qt::meta(w), c"tryLoadNextPage()".as_ptr()), &0);
    } else if let Some(row) = v["row"].as_i64() {
        let select: extern "C-unwind" fn(usize, i32) =
            qt::bind_dyn(W5, "?selectRow@QTableView@@QEAAXH@Z")?;
        select(first(w, "QTableWidget", None)?, row as i32);
    } else if let Some(text) = v["text"].as_str() {
        // As typed: the edit window hands on only a text that was changed by an input.
        let all: extern "C-unwind" fn(usize) =
            qt::bind_dyn(W5, "?selectAll@QPlainTextEdit@@QEAAXXZ")?;
        let set: extern "C-unwind" fn(usize, *const c_void) =
            qt::bind_dyn(W5, "?insertPlainText@QPlainTextEdit@@QEAAXAEBVQString@@@Z")?;
        let editor = first(w, "QPlainTextEdit", None)?;
        all(editor);
        qt::with_string(text, |s| set(editor, s))?;
    } else {
        let close: extern "C-unwind" fn(usize) -> bool =
            qt::bind_dyn(W5, "?close@QWidget@@QEAA_NXZ")?;
        close(w);
    }
    Ok(())
}

/// What the shell draws: the window's title, its labels and buttons by name, the scripts and the
/// lines of its text with their colors.
fn state(w: usize) -> Result<Json, String> {
    let label = "?text@QLabel@@QEBA?AVQString@@XZ";
    let visible: extern "C-unwind" fn(usize, usize) -> bool =
        qt::bind_dyn(W5, "?isVisibleTo@QWidget@@QEBA_NPEBV1@@Z")?;
    let enabled: extern "C-unwind" fn(usize) -> bool =
        qt::bind_dyn(W5, "?isEnabled@QWidget@@QEBA_NXZ")?;
    let checked: extern "C-unwind" fn(usize) -> bool =
        qt::bind_dyn(W5, "?isChecked@QAbstractButton@@QEBA_NXZ")?;
    let mut parts = Map::new();
    let button = "?text@QAbstractButton@@QEBA?AVQString@@XZ";
    for (class, text) in [("QLabel", label), ("QAbstractButton", button)] {
        for part in qt::children(w, class, None)? {
            let name = qt::object_name(part)?;
            if !name.is_empty() && visible(part, w) {
                let on = class == "QAbstractButton" && checked(part);
                let part = json!([qt::string_of(part, text)?, enabled(part), on]);
                parts.insert(name, part);
            }
        }
    }
    let mut state = json!({ "title": qt::window_title(w)?, "parts": parts });
    if let Some(&table) = qt::children(w, "QTableWidget", None)?.first() {
        let rows: extern "C-unwind" fn(usize) -> i32 =
            qt::bind_dyn(W5, "?rowCount@QTableWidget@@QEBAHXZ")?;
        let row: extern "C-unwind" fn(usize) -> i32 =
            qt::bind_dyn(W5, "?currentRow@QTableWidget@@QEBAHXZ")?;
        let cell: extern "C-unwind" fn(usize, i32, i32) -> usize =
            qt::bind_dyn(W5, "?cellWidget@QTableWidget@@QEBAPEAVQWidget@@HH@Z")?;
        let scripts = (0..rows(table)).map(|r| {
            // Its first cell holds the mark of a script without open conflicts.
            let mark = cell(table, r, 0);
            let mark = visible(first(mark, "QLabel", None)?, mark);
            Ok(json!([qt::string_of(cell(table, r, 1), label)?, mark]))
        });
        state["scripts"] = json!(scripts.collect::<Result<Vec<_>, String>>()?);
        state["row"] = json!(row(table));
    }
    let (lines, at) = lines(first(w, "QPlainTextEdit", None)?)?;
    state["lines"] = json!(lines);
    state["at"] = json!(at);
    Ok(state)
}

/// The versions of a script: the table's columns and rows, those that are chosen, the texts around
/// the table and its buttons.
fn history(w: usize) -> Result<Json, String> {
    let table = first(w, "QTableWidget", None)?;
    let visible: extern "C-unwind" fn(usize, usize) -> bool =
        qt::bind_dyn(W5, "?isVisibleTo@QWidget@@QEBA_NPEBV1@@Z")?;
    let enabled: extern "C-unwind" fn(usize) -> bool =
        qt::bind_dyn(W5, "?isEnabled@QWidget@@QEBA_NXZ")?;
    let rows: extern "C-unwind" fn(usize) -> i32 =
        qt::bind_dyn(W5, "?rowCount@QTableWidget@@QEBAHXZ")?;
    let columns: extern "C-unwind" fn(usize) -> i32 =
        qt::bind_dyn(W5, "?columnCount@QTableWidget@@QEBAHXZ")?;
    let hidden: extern "C-unwind" fn(usize, i32) -> bool =
        qt::bind_dyn(W5, "?isColumnHidden@QTableView@@QEBA_NH@Z")?;
    let head: extern "C-unwind" fn(usize, i32) -> usize = qt::bind_dyn(
        W5,
        "?horizontalHeaderItem@QTableWidget@@QEBAPEAVQTableWidgetItem@@H@Z",
    )?;
    let item: extern "C-unwind" fn(usize, i32, i32) -> usize =
        qt::bind_dyn(W5, "?item@QTableWidget@@QEBAPEAVQTableWidgetItem@@HH@Z")?;
    let chosen: extern "C-unwind" fn(usize) -> bool =
        qt::bind_dyn(W5, "?isSelected@QTableWidgetItem@@QEBA_NXZ")?;
    let text = |item| match item {
        0 => Ok(String::new()),
        _ => qt::string_of(item, "?text@QTableWidgetItem@@QEBA?AVQString@@XZ"),
    };
    let shown: Vec<_> = (0..columns(table)).filter(|&c| !hidden(table, c)).collect();
    let row = |r| (shown.iter().map(|&c| text(item(table, r, c)))).collect::<Result<Vec<_>, _>>();
    let count = rows(table);
    let labels = (qt::children(w, "QLabel", None)?.into_iter())
        .filter(|&l| visible(l, w))
        .map(|l| qt::string_of(l, "?text@QLabel@@QEBA?AVQString@@XZ"));
    let buttons = (qt::children(w, "QPushButton", None)?.into_iter()).map(|b| {
        let text = qt::string_of(b, "?text@QAbstractButton@@QEBA?AVQString@@XZ")?;
        Ok(json!([text, enabled(b), visible(b, w)]))
    });
    Ok(json!({
        "title": qt::window_title(w)?,
        "columns": (shown.iter().map(|&c| text(head(table, c)))).collect::<Result<Vec<_>, _>>()?,
        "versions": (0..count).map(row).collect::<Result<Vec<_>, _>>()?,
        "chosen": (0..count)
            .filter(|&r| matches!(item(table, r, 0), i if i != 0 && chosen(i)))
            .collect::<Vec<_>>(),
        "labels": labels.collect::<Result<Vec<_>, _>>()?,
        "buttons": buttons.collect::<Result<Vec<_>, String>>()?,
    }))
}

/// The lines of `editor`, each with its color and its background's, and which one the caret is in.
fn lines(editor: usize) -> Result<(Vec<Json>, usize), String> {
    type Returns = extern "C-unwind" fn(usize, &mut usize) -> usize;
    let selections: Returns = qt::bind_dyn(
        W5,
        "?extraSelections@QPlainTextEdit@@QEBA?AV?$QList@UExtraSelection@QTextEdit@@@@XZ",
    )?;
    let caret: Returns = qt::bind_dyn(W5, "?textCursor@QPlainTextEdit@@QEBA?AVQTextCursor@@XZ")?;
    let cursor = |name: &str| {
        qt::bind_dyn::<extern "C-unwind" fn(&usize) -> i32>(
            GUI,
            &format!("?{name}@QTextCursor@@QEBAHXZ"),
        )
    };
    let [start, end, position] = ["selectionStart", "selectionEnd", "position"].map(cursor);
    let (start, end, position) = (start?, end?, position?);
    let drop_cursor: extern "C-unwind" fn(&mut usize) =
        qt::bind_dyn(GUI, "??1QTextCursor@@QEAA@XZ")?;
    let drop_format: extern "C-unwind" fn(&mut usize) =
        qt::bind_dyn(GUI, "??1QTextFormat@@QEAA@XZ")?;
    let brush: extern "C-unwind" fn(&usize, &mut usize, i32) -> usize =
        qt::bind_dyn(GUI, "?brushProperty@QTextFormat@@QEBA?AVQBrush@@H@Z")?;
    let drop_brush: extern "C-unwind" fn(&mut usize) = qt::bind_dyn(GUI, "??1QBrush@@QEAA@XZ")?;
    let color = |format: &usize, property| {
        let mut b = 0;
        brush(format, &mut b, property);
        // SAFETY: QBrushData is its count, its style and a QColor: its kind and four u16, alpha first.
        let (style, [_, r, g, b8]) = unsafe {
            let data = b as *const u8;
            (*data.add(4).cast::<i32>(), *data.add(12).cast::<[u16; 4]>())
        };
        drop_brush(&mut b);
        (style != 0).then(|| u32::from_be_bytes([0, r, g, b8].map(|c| (c >> 8) as u8)))
    };
    let text = qt::string_of(editor, "?toPlainText@QPlainTextEdit@@QEBA?AVQString@@XZ")?;
    let mut at = 0;
    let mut lines: Vec<_> = (text.split('\n'))
        .map(|l| {
            let from = at;
            at += l.encode_utf16().count() as i32 + 1;
            (from, l, [None; 2])
        })
        .collect();
    let mut list = 0;
    selections(editor, &mut list);
    // SAFETY: QList's data: its count, its room, the first and last place, then the places, here of
    // a QTextCursor and a QTextFormat each. Only the few bytes of the list itself stay behind.
    unsafe {
        let [first, last] = *((list + 8) as *const [i32; 2]);
        for i in first..last {
            let item = &mut **((list + 16) as *const *mut [usize; 3]).add(i as usize);
            let (from, to) = (start(&item[0]), end(&item[0]));
            let colors = [0x821, 0x820].map(|p| color(&item[1], p));
            let inside = |l: &&mut (i32, &str, _)| (from..to.max(from + 1)).contains(&l.0);
            lines.iter_mut().filter(inside).for_each(|l| l.2 = colors);
            drop_cursor(&mut item[0]);
            drop_format(&mut item[1]);
        }
    }
    let mut c = 0;
    caret(editor, &mut c);
    let at = position(&c);
    drop_cursor(&mut c);
    let at = lines.iter().rposition(|l| l.0 <= at).unwrap_or(0);
    let lines = lines.iter().map(|(_, l, [fg, bg])| json!([l, fg, bg]));
    Ok((lines.collect(), at))
}
