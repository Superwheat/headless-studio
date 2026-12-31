//! QFontDialog's data source. Query only the currently selected family, on demand.
//! No QFontDialog or widgets are constructed in the engine.
use super::{Deserialize, Value, c_void, json, qt};

const GUI: &str = "Qt5Gui.dll";
type Str = *const c_void;
type List = *mut c_void;
type Db = usize;

fn database() -> Result<Db, String> {
    let mut db = 0;
    qt::bind_dyn::<extern "C" fn(&mut Db) -> *mut Db>(GUI, "??0QFontDatabase@@QEAA@XZ")?(&mut db);
    Ok(db)
}

/// QFontDialog::setCurrentFont (0x1fce0e) resolves pixel fonts via QFontInfo.
pub(super) fn points(font: usize, size: i32) -> Result<i32, String> {
    if size != -1 {
        return Ok(size);
    }
    let init: extern "C" fn(&mut usize, usize) -> usize =
        qt::bind_dyn(GUI, "??0QFontInfo@@QEAA@AEBVQFont@@@Z")?;
    let points: extern "C" fn(&usize) -> i32 = qt::bind_dyn(GUI, "?pointSize@QFontInfo@@QEBAHXZ")?;
    let free: extern "C" fn(&mut usize) = qt::bind_dyn(GUI, "??1QFontInfo@@QEAA@XZ")?;
    let mut info = 0;
    init(&mut info, font);
    let size = points(&info);
    free(&mut info);
    Ok(size)
}

/// QFontDialog::setCurrentFont uses styleString, which can retain a face name like Semibold
/// that the shorter FontPropertyItem label does not contain.
pub(super) fn style_string(font: usize) -> Result<String, String> {
    let style: extern "C" fn(&Db, &mut usize, usize) -> *mut usize = qt::bind_dyn(
        GUI,
        "?styleString@QFontDatabase@@QEAA?AVQString@@AEBVQFont@@@Z",
    )?;
    let mut s = 0;
    style(&database()?, &mut s, font);
    // SAFETY: styleString returns an owned QString through its hidden slot.
    let text = unsafe { qt::borrowed((&raw const s).cast()) };
    unsafe { qt::drop_string(s as _) };
    Ok(text)
}

/// As QFontDialogPrivate::_q_updateSample (Qt5Widgets 0x1fb180). The descriptor setter
/// takes a copy and the caller destroys the QFont.
pub(super) fn select(
    out: &mut [u8; 16],
    family: &str,
    style: &str,
    size: i32,
    strike: bool,
    underline: bool,
) -> Result<(), String> {
    let db = database()?;
    let font: extern "C" fn(&Db, *mut u8, Str, Str, i32) -> *mut u8 =
        qt::bind_dyn(GUI, "?font@QFontDatabase@@QEBA?AVQFont@@AEBVQString@@0H@Z")?;
    let effect = |name| qt::bind_dyn::<extern "C" fn(*mut u8, bool)>(GUI, name);
    let set_strike = effect("?setStrikeOut@QFont@@QEAAX_N@Z")?;
    let set_underline = effect("?setUnderline@QFont@@QEAAX_N@Z")?;
    let out = out.as_mut_ptr();
    qt::with_string(family, |f| {
        qt::with_string(style, |s| font(&db, out, f, s, size))
    })??;
    set_strike(out, strike);
    set_underline(out, underline);
    Ok(())
}

#[derive(Deserialize)]
pub(super) struct Query {
    token: u64,
    family: String,
    system: u32,
    list: bool,
    initial: bool,
}

impl Query {
    pub(super) fn read(self) -> Result<Value, String> {
        let db = database()?;
        let mut data = json!({ "token": self.token, "system": self.system });
        if self.initial {
            let button = qt::bind_dyn(
                GUI,
                "?defaultStandardButtonText@QPlatformTheme@@SA?AVQString@@H@Z",
            )?;
            data["buttons"] = json!([
                qt::string_for(button, 0x400)?,
                qt::string_for(button, 0x400000)?
            ]);
            let meta = qt::bind_dyn(
                "Qt5Widgets.dll",
                "?staticMetaObject@QFontDialog@@2UQMetaObject@@B",
            )?;
            // QFontDialogPrivate::retranslateStrings (0x1fcb30).
            let labels = [
                c"&Font",
                c"Font st&yle",
                c"&Size",
                c"Effects",
                c"Stri&keout",
                c"&Underline",
                c"Sample",
                c"Wr&iting System",
            ]
            .map(|s| qt::tr(meta, s.as_ptr(), None))
            .into_iter()
            .collect::<Result<Vec<_>, _>>()?;
            data["labels"] = json!(labels);
            let name = qt::bind_dyn(
                GUI,
                "?writingSystemName@QFontDatabase@@SA?AVQString@@W4WritingSystem@1@@Z",
            )?;
            let sample = qt::bind_dyn(
                GUI,
                "?writingSystemSample@QFontDatabase@@SA?AVQString@@W4WritingSystem@1@@Z",
            )?;
            let mut systems = Vec::new();
            // The constructor (0x1fc200) stops at WritingSystemsCount or the first empty name.
            for i in 0..34 {
                let text = qt::string_for(name, i)?;
                if text.is_empty() {
                    break;
                }
                systems.push([text, qt::string_for(sample, i)?]);
            }
            data["systems"] = json!(systems);
        }
        let mut family = self.family;
        let mut list = std::ptr::null_mut();
        if self.list {
            let families: extern "C" fn(&Db, &mut List, u32) -> *mut List = qt::bind_dyn(
                GUI,
                "?families@QFontDatabase@@QEBA?AVQStringList@@W4WritingSystem@1@@Z",
            )?;
            let private: extern "C" fn(&Db, Str) -> bool =
                qt::bind_dyn(GUI, "?isPrivateFamily@QFontDatabase@@QEBA_NAEBVQString@@@Z")?;
            families(&db, &mut list, self.system);
            // SAFETY: the QStringList returned by value owns its strings.
            let mut names = unsafe { qt::owned_list(list) };
            names.retain(|f| !qt::with_string(f, |s| private(&db, s)).unwrap_or(true));
            // updateFamilies (0x1fd1b0): exact foundry, family, application font, first row.
            if !names.contains(&family) {
                let base = family.split(" [").next().unwrap_or_default();
                let mut app = [0usize; 2];
                qt::bind_dyn::<extern "C" fn(&mut [usize; 2]) -> usize>(GUI, "??0QFont@@QEAA@XZ")?(
                    &mut app,
                );
                let fallback = super::qstring(
                    app.as_ptr() as usize,
                    GUI,
                    "?family@QFont@@QEBA?AVQString@@XZ",
                );
                qt::bind_dyn::<extern "C" fn(&mut [usize; 2])>(GUI, "??1QFont@@QEAA@XZ")?(&mut app);
                let fallback = fallback?;
                family = names
                    .iter()
                    .find(|f| f.split(" [").next() == Some(base))
                    .or_else(|| names.iter().find(|f| **f == fallback))
                    .or(names.first())
                    .cloned()
                    .unwrap_or_default();
            }
            data["families"] = json!(names);
        }
        data["family"] = json!(family);
        let styles: extern "C" fn(&Db, &mut List, Str) -> *mut List = qt::bind_dyn(
            GUI,
            "?styles@QFontDatabase@@QEBA?AVQStringList@@AEBVQString@@@Z",
        )?;
        let sizes: extern "C" fn(&Db, &mut List, Str, Str) -> *mut List = qt::bind_dyn(
            GUI,
            "?pointSizes@QFontDatabase@@QEAA?AV?$QList@H@@AEBVQString@@0@Z",
        )?;
        let scalable: extern "C" fn(&Db, Str, Str) -> bool = qt::bind_dyn(
            GUI,
            "?isSmoothlyScalable@QFontDatabase@@QEBA_NAEBVQString@@0@Z",
        )?;
        let weight: extern "C" fn(&Db, Str, Str) -> i32 =
            qt::bind_dyn(GUI, "?weight@QFontDatabase@@QEBAHAEBVQString@@0@Z")?;
        let italic: extern "C" fn(&Db, Str, Str) -> bool =
            qt::bind_dyn(GUI, "?italic@QFontDatabase@@QEBA_NAEBVQString@@0@Z")?;
        data["styles"] = qt::with_string(&family, |f| {
            styles(&db, &mut list, f);
            // SAFETY: styles returns an owned QStringList. pointSizes returns an owned QList<int>.
            let mut rows = Vec::new();
            for name in unsafe { qt::owned_list(list) } {
                rows.push(qt::with_string(&name, |s| {
                    sizes(&db, &mut list, f, s);
                    let points = unsafe { qt::owned_ints(list) };
                    json!({ "name": name, "sizes": points, "scalable": scalable(&db, f, s),
                        "weight": weight(&db, f, s), "italic": italic(&db, f, s) })
                })?);
            }
            Ok::<_, String>(Value::Array(rows))
        })??;
        Ok(data)
    }
}
