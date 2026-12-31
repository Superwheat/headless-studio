//! The engine's QTreeWidget models hold statistics unavailable to GetJobsInfo
//! (including CV) and ScriptContext's per-script counters. Only copy display
//! strings and tree state to the shell. No item pointer survives a sample.
use super::*;
use renium_ipc::{ScriptRow, ScriptWindow};
use std::{
    cell::RefCell,
    hash::{BuildHasher, RandomState},
};

struct Table {
    kind: ScriptWindow,
    tree: Tracked,
    timer: Tracked,
}

thread_local! {
    static TABLES: RefCell<Vec<Table>> = const { RefCell::new(Vec::new()) };
}

// Only the Qt exports live for the process lifetime. Avoid resolving each
// symbol (UTF-16 module and CString allocations) on every visible sample.
macro_rules! qt_exports {
    ($dll:literal; $($name:ident: $signature:ty = $symbol:literal;)+) => {
        $(let $name = {
            static SLOT: OnceLock<Result<$signature, String>> = OnceLock::new();
            *SLOT.get_or_init(|| bind_dyn($dll, $symbol))
                .as_ref()
                .map_err(Clone::clone)?
        };)+
    };
}

fn table(q: &Qt, kind: ScriptWindow, close: bool) -> Result<Option<(usize, usize)>, String> {
    let cached = TABLES.with_borrow_mut(|tables| {
        let i = tables.iter().position(|t| t.kind == kind)?;
        let pair = tables[i].tree.live().zip(tables[i].timer.live());
        if close || pair.is_none() {
            tables.swap_remove(i);
            return None;
        }
        pair
    });
    if close || cached.is_some() {
        return Ok(cached);
    }
    let (class, ms) = match kind {
        ScriptWindow::ScriptPerformance => (c"RobloxScriptReview", 200),
        ScriptWindow::Diagnostics => (c"RobloxDiagnosticsView", 200),
        ScriptWindow::TaskScheduler => (c"RobloxTaskScheduler", 1000),
        _ => unreachable!(),
    };
    qt_exports! { "Qt5Widgets.dll";
        is_window: unsafe extern "C-unwind" fn(usize) -> bool = "?isWindow@QWidget@@QEBA_NXZ";
    }
    let mut widgets = std::ptr::null_mut();
    // SAFETY: QApplication::allWidgets returns a list of live widgets on this thread.
    unsafe { (q.all_widgets)(&mut widgets) };
    let tree = q
        .list(widgets)
        .into_iter()
        .map(|w| w as usize)
        .find(|&w| inherits(w, class) && inherits(w, c"QTreeWidget") && !unsafe { is_window(w) })
        .ok_or_else(|| format!("No {kind:?} table in this session"))?;
    let meta = export("Qt5Core.dll", "?staticMetaObject@QTimer@@2UQMetaObject@@B")?;
    let interval: Get<i32> = bind_dyn("Qt5Core.dll", "?interval@QTimer@@QEBAHXZ")?;
    let timer = matching_children(tree, meta, None, false)?
        .into_iter()
        // SAFETY: only live QTimer children of this tree on the GUI thread.
        .find(|&timer| unsafe { interval(timer) } == ms)
        .ok_or_else(|| format!("No {kind:?} sample timer"))?;
    let entry = Table {
        kind,
        tree: track(tree)?,
        timer: track(timer)?,
    };
    TABLES.with_borrow_mut(|tables| tables.push(entry));
    Ok(Some((tree, timer)))
}

type Get<T> = unsafe extern "C-unwind" fn(usize) -> T;

/// Called on the GUI thread. The header row carries the sort column (1-based,
/// zero if hidden), order bit and minimum width. A fit response is a single
/// cell-less row with the requested section and Qt's measured width.
pub(crate) fn rows(kind: ScriptWindow, query: &str) -> Result<Vec<ScriptRow>, String> {
    let q = qt()?;
    let Some((tree, timer)) = table(q, kind, query == "close")? else {
        return Ok(Vec::new());
    };
    if query.is_empty() {
        // The slots at 0x95a1eb0, 0x95a3f70 and 0x95a5280 stop when their
        // tree is hidden. Sample once without showing the dock or starting a timer.
        const VISIBLE: i32 = 15; // Qt::WA_WState_Visible
        qt_exports! { "Qt5Widgets.dll";
            visible: Get<bool> = "?isVisible@QWidget@@QEBA_NXZ";
            set: unsafe extern "C-unwind" fn(usize, i32, bool) = "?setAttribute@QWidget@@QEAAXW4WidgetAttribute@Qt@@_N@Z";
        }
        qt_exports! { "Qt5Core.dll";
            timeout: unsafe extern "C-unwind" fn(usize, u8) = "?timeout@QTimer@@QEAAXUQPrivateSignal@1@@Z";
        }
        // SAFETY: live tree and its timer on the GUI thread. Qt 5 passes the
        // empty QPrivateSignal tag in DL. Recheck lifetime after signal delivery.
        unsafe {
            if !visible(tree) {
                let guard = track(tree)?;
                set(tree, VISIBLE, true);
                timeout(timer, 0);
                if guard.live().is_none() {
                    return Ok(Vec::new());
                }
                set(tree, VISIBLE, false);
            }
        }
    }
    if let Some(keys) = query.strip_prefix("key:") {
        let mut keys = keys.split(':');
        if let (Some(vk @ (0x0d | 0x20..=0x28 | 0x2a | 0x2b | 0x2d)), Some(mods)) = (
            keys.next().and_then(|k| k.parse::<u16>().ok()),
            keys.next().and_then(|m| m.parse::<u8>().ok()),
        ) {
            let text = match vk {
                0x2a => "*",
                0x2b => "+",
                0x2d => "-",
                _ => "",
            };
            for down in [true, false] {
                let event = renium_ipc::PluginInputEvent::Key {
                    vk,
                    scan: 0,
                    down,
                    repeat: false,
                    mods,
                    text: "",
                };
                crate::plugins::input(tree, event, text)?;
            }
        }
    }
    qt_exports! { "Qt5Widgets.dll";
        columns: Get<i32> = "?columnCount@QTreeWidget@@QEBAHXZ";
        header: Get<usize> = "?header@QTreeView@@QEBAPEAVQHeaderView@@XZ";
        labels: Get<usize> = "?headerItem@QTreeWidget@@QEBAPEAVQTreeWidgetItem@@XZ";
        root: Get<usize> = "?invisibleRootItem@QTreeWidget@@QEBAPEAVQTreeWidgetItem@@XZ";
        child: unsafe extern "C-unwind" fn(usize, i32) -> usize = "?child@QTreeWidgetItem@@QEBAPEAV1@H@Z";
        count: Get<i32> = "?childCount@QTreeWidgetItem@@QEBAHXZ";
        hidden: Get<bool> = "?isHidden@QTreeWidgetItem@@QEBA_NXZ";
        expanded: Get<bool> = "?isExpanded@QTreeWidgetItem@@QEBA_NXZ";
        selected: Get<bool> = "?isSelected@QTreeWidgetItem@@QEBA_NXZ";
        current_item: Get<usize> = "?currentItem@QTreeWidget@@QEBAPEAVQTreeWidgetItem@@XZ";
        spanned: Get<bool> = "?isFirstColumnSpanned@QTreeWidgetItem@@QEBA_NXZ";
        text: unsafe extern "C-unwind" fn(usize, *mut Shared, i32) -> *mut Shared = "?text@QTreeWidgetItem@@QEBA?AVQString@@H@Z";
        sorted: Get<i32> = "?sortIndicatorSection@QHeaderView@@QEBAHXZ";
        order: Get<i32> = "?sortIndicatorOrder@QHeaderView@@QEBA?AW4SortOrder@Qt@@XZ";
        shown: Get<bool> = "?isSortIndicatorShown@QHeaderView@@QEBA_NXZ";
        minimum: Get<i32> = "?minimumSectionSize@QHeaderView@@QEBAHXZ";
    }
    // SAFETY: these exported members operate on the live QTreeWidget and
    // its owned header/items, only on the GUI thread. QString uses a hidden
    // return slot and q.text releases the returned reference.
    unsafe {
        let (columns, h) = (columns(tree), header(tree));
        if let Some(c) = query
            .strip_prefix("fit:")
            .and_then(|s| s.parse::<i32>().ok())
            && (0..columns).contains(&c)
        {
            qt_exports! { "Qt5Widgets.dll";
                fit: unsafe extern "C-unwind" fn(usize, i32) = "?resizeColumnToContents@QTreeView@@QEAAXH@Z";
                width: unsafe extern "C-unwind" fn(usize, i32) -> i32 = "?sectionSize@QHeaderView@@QEBAHH@Z";
            }
            fit(tree, c);
            return Ok(vec![ScriptRow {
                id: width(h, c) as u64,
                line: c as u32,
                cells: Vec::new(),
            }]);
        }
        if let Some(c) = query
            .strip_prefix("sort:")
            .and_then(|s| s.parse::<i32>().ok())
            && kind != ScriptWindow::Diagnostics
            && (0..columns).contains(&c)
        {
            qt_exports! { "Qt5Widgets.dll";
                set: unsafe extern "C-unwind" fn(usize, i32, i32) = "?setSortIndicator@QHeaderView@@QEAAXHW4SortOrder@Qt@@@Z";
                click: unsafe extern "C-unwind" fn(usize, i32) = "?sectionClicked@QHeaderView@@QEAAXH@Z";
            }
            set(h, c, if c == sorted(h) { 1 - order(h) } else { 0 });
            // ScriptReview enables sorting only on the first section click.
            click(h, c);
        }
        let cells = |item, n| {
            (0..n)
                .map(|c| {
                    let mut s = Shared(std::ptr::null_mut());
                    text(item, &mut s, c);
                    q.text(s)
                })
                .collect()
        };
        let mut rows = vec![ScriptRow {
            id: ((minimum(h) as u64) << 1) | order(h) as u64,
            line: if shown(h) { (sorted(h) + 1) as u32 } else { 0 },
            cells: cells(labels(tree), columns),
        }];
        // Qt can reorder siblings with the same caption between paint and
        // click. Keep an opaque identity, never an address, in the snapshot.
        static KEYS: OnceLock<RandomState> = OnceLock::new();
        let keys = KEYS.get_or_init(RandomState::new);
        let mut fields = query.split(':');
        let action = fields.next();
        let target = fields.next().and_then(|s| s.parse::<u64>().ok());
        let column = fields.next().and_then(|s| s.parse::<i32>().ok());
        let current = current_item(tree);
        let mut stack = vec![(root(tree), 0)];
        while let Some((parent, next)) = stack.pop() {
            if next >= count(parent) {
                continue;
            }
            stack.push((parent, next + 1));
            let item = child(parent, next);
            if hidden(item) {
                continue;
            }
            let cells: Vec<String> = cells(item, if spanned(item) { 1 } else { columns });
            let key = keys.hash_one((tree, parent, item, cells.first())) >> 4;
            if target == Some(key)
                && let Some(c) = column.filter(|&c| (0..cells.len() as i32).contains(&c))
            {
                if action == Some("toggle") {
                    qt_exports! { "Qt5Widgets.dll";
                        set: unsafe extern "C-unwind" fn(usize, bool) = "?setExpanded@QTreeWidgetItem@@QEAAX_N@Z";
                    }
                    set(item, !expanded(item));
                } else if action == Some("click") {
                    type Click = unsafe extern "C-unwind" fn(usize, usize, i32);
                    qt_exports! { "Qt5Widgets.dll";
                        current: Click = "?setCurrentItem@QTreeWidget@@QEAAXPEAVQTreeWidgetItem@@H@Z";
                    }
                    current(tree, item, c);
                    if kind == ScriptWindow::ScriptPerformance {
                        qt_exports! { "Qt5Widgets.dll";
                            clicked: Click = "?itemClicked@QTreeWidget@@QEAAXPEAVQTreeWidgetItem@@H@Z";
                        }
                        clicked(tree, item, c);
                    }
                    // Re-read selection without sampling again and rebuilding the tree.
                    return self::rows(kind, "selection");
                }
            }
            let open = expanded(item);
            let state = if count(item) == 0 {
                0
            } else {
                1 + u64::from(open)
            };
            rows.push(ScriptRow {
                id: (key << 4)
                    | state
                    | (u64::from(selected(item)) * ScriptRow::PERF_SELECTED)
                    | (u64::from(item == current) * ScriptRow::PERF_CURRENT),
                line: stack.len() as u32 - 1,
                cells,
            });
            if open {
                stack.push((item, 0));
            }
        }
        Ok(rows)
    }
}
