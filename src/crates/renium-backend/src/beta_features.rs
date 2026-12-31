//! Beta Features through Studio's own BetaFeaturesController, found as RobloxBetaFeaturesDialog's
//! opener finds it. Opening reads the rows and their check states from the controller's model, as
//! the dialog's showEvent does, and each Learn More URL where the release keeps it. Saving calls
//! the controller's Save handler with the dialog's arguments, so the store, the account sync and
//! the restart question are Studio's own. The dialog's QSettings values (its geometry, the legal
//! acceptances) go through Studio's own QSettings, so they land where Studio keeps them.
use crate::{luau, qt, trace::line};
use core::ffi::{CStr, c_void};
use renium_ipc::Message;
use serde::Deserialize;
use std::collections::HashMap;
use std::mem::transmute;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicI32, Ordering::AcqRel};

/// RVAs from the UI spec, and for Save the dialog's arguments.
#[derive(Deserialize)]
struct Command {
    /// The service map, the controller's key in it, the map's find, the entry's object getter and
    /// the interface type the object is cast to.
    controller: [u32; 5],
    model: u32,
    locale: Option<[u32; 3]>,
    #[serde(default)]
    translations: Vec<[u32; 2]>,
    save: u32,
    /// The Learn More URLs' std::strings.
    urls: Vec<u32>,
    /// Read the rows, and these QSettings keys.
    #[serde(default)]
    open: Option<Vec<String>>,
    /// The checked names, the auto-enrollment toggle and whether every row is checked.
    #[serde(default)]
    checked: Option<(Vec<String>, bool, bool)>,
    /// QSettings values to write: a bool, or a byte array.
    #[serde(default)]
    set: Vec<(String, serde_json::Value)>,
}

/// QHashData, the data of a QSet<QString>.
#[repr(C)]
struct Hash {
    _fake_next: *mut Node,
    buckets: *mut *mut Node,
    ref_: AtomicI32,
    size: i32,
    _node_size: i32,
    _user_num_bits: i16,
    num_bits: i16,
    num_buckets: i32,
    seed: u32,
}

/// QHashNode<QString, QHashDummyValue>.
#[repr(C)]
struct Node {
    next: *mut Node,
    h: u32,
    key: *mut c_void,
}

type Duplicate = unsafe extern "C-unwind" fn(*mut Node, *mut c_void);
type Delete = unsafe extern "C-unwind" fn(*mut Node);

/// Nothing to copy: the set is built from QHashData's shared empty data.
unsafe extern "C-unwind" fn duplicate(_: *mut Node, _: *mut c_void) {}

unsafe extern "C-unwind" fn delete(node: *mut Node) {
    // SAFETY: the node's key is the QString this set holds.
    unsafe { qt::drop_string((*node).key) }
}

/// The set RobloxBetaFeaturesDialog passes to Save, built as its QSet<QString>::insert builds one.
unsafe fn set(names: &[String]) -> Result<*mut Hash, String> {
    let c = "Qt5Core.dll";
    let null: *mut Hash = qt::bind_dyn(c, "?shared_null@QHashData@@2U1@B")?;
    let detach: unsafe extern "C-unwind" fn(*mut Hash, Duplicate, Delete, i32, i32) -> *mut Hash =
        qt::bind_dyn(
            c,
            "?detach_helper@QHashData@@QEAAPEAU1@P6AXPEAUNode@1@PEAX@ZP6AX0@ZHH@Z",
        )?;
    let allocate: unsafe extern "C-unwind" fn(*mut Hash, i32) -> *mut Node =
        qt::bind_dyn(c, "?allocateNode@QHashData@@QEAAPEAXH@Z")?;
    let rehash: unsafe extern "C-unwind" fn(*mut Hash, i32) =
        qt::bind_dyn(c, "?rehash@QHashData@@QEAAXH@Z")?;
    let hash: unsafe extern "C-unwind" fn(*const *mut c_void, u32) -> u32 =
        qt::bind_dyn(c, "?qHash@@YAIAEBVQString@@I@Z")?;
    // SAFETY: QHashData's members on data this function owns until it returns it.
    unsafe {
        let d = detach(null, duplicate, delete, size_of::<Node>() as i32, 8);
        for name in names {
            let key = qt::new_string(name)?;
            let h = hash(&key, (*d).seed);
            if (*d).size >= (*d).num_buckets {
                rehash(d, (*d).num_bits as i32 + 1);
            }
            let mut slot = (*d).buckets.add((h % (*d).num_buckets as u32) as usize);
            while *slot != d.cast() {
                slot = &mut (**slot).next;
            }
            let node = allocate(d, 8);
            node.write(Node {
                next: d.cast(),
                h,
                key,
            });
            *slot = node;
            (*d).size += 1;
        }
        Ok(d)
    }
}

/// BetaFeaturesController, looked up in Studio's service map as the opener looks it up.
unsafe fn controller(base: usize, [map, key, find, entry, kind]: [u32; 5]) -> Option<usize> {
    // SAFETY: functions and statics at RVAs renium-prep read from the opener's own calls.
    unsafe {
        let find: unsafe extern "C-unwind" fn(
            usize,
            *mut [usize; 2],
            *const usize,
        ) -> *mut [usize; 2] = transmute(base + find as usize);
        let entry: unsafe extern "C-unwind" fn(usize) -> usize = transmute(base + entry as usize);
        let map = *((base + map as usize) as *const usize);
        if map == 0 {
            return None;
        }
        let mut at = [0usize; 2];
        find(map, &mut at, &(base + key as usize));
        if at[0] == 0 {
            return None;
        }
        // The map's entries are {key, value} pairs, indexed as the opener indexes them.
        let entries = *((at[0] + 0x20) as *const usize);
        let object = entry(*((entries + (at[1] as u32 as usize) * 16 + 8) as *const usize));
        let cast: unsafe extern "C-unwind" fn(usize, usize) -> usize =
            transmute(*(*(object as *const *const usize)).add(1));
        Some(cast(object, base + kind as usize)).filter(|&c| c != 0)
    }
}

/// Ask RestartController's restart question, with its title, text and an empty warning, as
/// RobloxSettingsDialog's closeEvent asks it, through the RestartController the controller
/// holds (`member`) and the question's vtable offset (`slot`). Main thread.
pub fn restart(
    lookup: [u32; 5],
    [member, slot]: [u32; 2],
    title: &str,
    text: &str,
) -> Result<(), String> {
    type Ask = unsafe extern "C-unwind" fn(usize, *const c_void, *const c_void, *const c_void);
    // SAFETY: the host image; the controller's member and the question's slot where Save's
    // continuation reads them, called with live QStrings on the main thread.
    unsafe {
        let base =
            windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) as usize;
        let c = controller(base, lookup).ok_or("no BetaFeaturesController in the service map")?;
        let restart = *((c + member as usize) as *const usize);
        if restart == 0 {
            return Err("no RestartController".into());
        }
        let ask: Ask = transmute(*(*(restart as *const *const usize)).add(slot as usize / 8));
        qt::with_string(title, |t| {
            qt::with_string(text, |x| qt::with_string("", |w| ask(restart, t, x, w)))
        })???;
    }
    Ok(())
}

/// # Safety
/// `at` must point to a live MSVC std::string.
pub(crate) unsafe fn string(at: usize) -> String {
    // SAFETY: caller contract.
    unsafe {
        let [len, cap] = [0x10, 0x18].map(|o| *((at + o) as *const usize));
        let text = if cap >= 16 {
            *(at as *const *const u8)
        } else {
            at as *const u8
        };
        String::from_utf8_lossy(std::slice::from_raw_parts(text, len)).into_owned()
    }
}

/// BetaFeaturesModel::get returns a shared_ptr<BetaFeatureInformation>.
/// Keep each title alive through the sort instead of fetching it on every comparison.
#[derive(Default)]
#[repr(C)]
struct Feature {
    object: usize,
    control: usize,
}

impl Drop for Feature {
    fn drop(&mut self) {
        // SAFETY: the model transferred one shared reference to us.
        unsafe { crate::release_shared(self.control) };
    }
}

/// The same QLocale and model strings as BetaFeaturesDialog::showEvent.
/// Called once on the main thread, with the live model and the prepared settings lookup.
unsafe fn localized(
    base: usize,
    [get, offset, slot]: [u32; 3],
    model: usize,
    names: &mut Vec<String>,
    text: &mut HashMap<String, String>,
) -> Result<Vec<[String; 2]>, String> {
    let core = "Qt5Core.dll";
    type Dtor = unsafe extern "C-unwind" fn(*mut usize);
    let new: unsafe extern "C-unwind" fn(*mut usize, *const usize) =
        qt::bind_dyn(core, "??0QCollator@@QEAA@AEBVQLocale@@@Z")?;
    let sensitivity: unsafe extern "C-unwind" fn(*mut usize, i32) = qt::bind_dyn(
        core,
        "?setCaseSensitivity@QCollator@@QEAAXW4CaseSensitivity@Qt@@@Z",
    )?;
    let compare: unsafe extern "C-unwind" fn(*const usize, usize, usize) -> i32 =
        qt::bind_dyn(core, "?compare@QCollator@@QEBAHAEBVQString@@0@Z")?;
    let free_collator: Dtor = qt::bind_dyn(core, "??1QCollator@@QEAA@XZ")?;
    let free_locale: Dtor = qt::bind_dyn(core, "??1QLocale@@QEAA@XZ")?;
    // SAFETY: get takes its QString by value. Its shared result holds two
    // QStrings at +8 and +16. QLocale and QCollator each have one d-pointer.
    unsafe {
        let find: unsafe extern "C-unwind" fn(usize, *mut Feature, *mut *mut c_void) =
            transmute(*(*(model as *const *const usize)).add(6));
        let mut rows = Vec::with_capacity(names.len());
        for name in names.drain(..) {
            let mut info = Feature::default();
            find(model, &mut info, &mut qt::new_string(&name)?);
            if info.object == 0 {
                return Err(format!("BetaFeaturesModel has no entry for {name}"));
            }
            rows.push((name, info));
        }
        let settings: unsafe extern "C-unwind" fn() -> usize = transmute(base + get as usize);
        let this = settings() + offset as usize;
        let locale: unsafe extern "C-unwind" fn(usize, *mut usize) =
            transmute(*(*(this as *const *const usize)).add(slot as usize / 8));
        let (mut lang, mut collator) = (0, 0);
        locale(this, &mut lang);
        new(&mut collator, &lang);
        sensitivity(&mut collator, 0);
        rows.sort_unstable_by(|(_, a), (_, b)| {
            compare(&collator, a.object + 8, b.object + 8).cmp(&0)
        });
        free_collator(&mut collator);
        free_locale(&mut lang);
        Ok(rows
            .into_iter()
            .map(|(name, info)| {
                // Like the checkbox slot, read the optional QString and
                // std::string only when both the terms and the key exist.
                let at = info.object;
                if *((at + 0x48) as *const u8) != 0 && *((at + 0x70) as *const u8) != 0 {
                    text.insert(string(at + 0x50), qt::borrowed((at + 0x40) as _));
                }
                names.push(name);
                [8, 16].map(|o| qt::borrowed((info.object + o) as _))
            })
            .collect())
    }
}

pub fn request(request: u64, body: &str) -> Result<(), String> {
    let c: Command = serde_json::from_str(body).map_err(|e| e.to_string())?;
    qt::on_main(move || {
        let state = run(c).unwrap_or_else(|e| {
            line(format_args!("beta features: {e}"));
            serde_json::Value::Null
        });
        luau::reply(request, Message::BetaFeatures(&state.to_string()));
    })
}

fn run(c: Command) -> Result<serde_json::Value, String> {
    // SAFETY: the host image, mapped for the process lifetime; the engine's main thread.
    unsafe {
        qt::settings(&[], &c.set)?;
        let base =
            windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) as usize;
        let controller =
            || controller(base, c.controller).ok_or("no BetaFeaturesController in the service map");
        if let Some((names, enrolled, all)) = c.checked {
            let save: unsafe extern "C-unwind" fn(usize, *const *mut Hash, bool, bool) =
                transmute(base + c.save as usize);
            line(format_args!(
                "beta features: save {names:?} enrolled {enrolled} all {all}"
            ));
            let set = set(&names)?;
            save(controller()?, &set, enrolled, all);
            if (*set).ref_.fetch_sub(1, AcqRel) == 1 {
                let free: unsafe extern "C-unwind" fn(*mut Hash, Delete) = qt::bind_dyn(
                    "Qt5Core.dll",
                    "?free_helper@QHashData@@QEAAXP6AXPEAUNode@1@@Z@Z",
                )?;
                free(set, delete);
            }
        }
        let Some(keys) = c.open else {
            return Ok(serde_json::Value::Null);
        };
        let model: unsafe extern "C-unwind" fn(usize) -> usize = transmute(base + c.model as usize);
        let model = model(controller()?);
        // BetaFeaturesModel's interface as the dialog calls it: getAll, isEnabled (taking its
        // QString by value), the auto-enrollment state and whether to show the Beta Channel
        // notice.
        let table = *(model as *const *const usize);
        let all: unsafe extern "C-unwind" fn(usize, *mut *mut c_void) -> *mut *mut c_void =
            transmute(*table.add(1));
        let enabled: unsafe extern "C-unwind" fn(usize, *mut *mut c_void) -> bool =
            transmute(*table.add(2));
        let enrolled: unsafe extern "C-unwind" fn(usize) -> bool = transmute(*table.add(3));
        let notice: unsafe extern "C-unwind" fn(usize) -> bool = transmute(*table.add(4));
        let mut list = null_mut();
        all(model, &mut list);
        let mut names = qt::owned_list(list);
        let mut text = HashMap::new();
        for [meta, key] in c.translations {
            let key = CStr::from_ptr((base + key as usize) as _);
            text.insert(
                key.to_string_lossy().into_owned(),
                qt::tr(base + meta as usize, key.as_ptr(), None)?,
            );
        }
        // Preserve the Alt shortcut in the host's StandardButton text.
        for (name, code) in [
            ("Save", 0x800),
            ("Cancel", 0x400000),
            ("Yes", 0x4000),
            ("No", 0x10000),
        ] {
            if let Some(label) = crate::message_box::button_text(code) {
                text.insert(name.to_owned(), label);
            }
        }
        let labels = c
            .locale
            .map(|lookup| localized(base, lookup, model, &mut names, &mut text))
            .transpose()?;
        let on = (names.iter())
            .map(|n| Ok(enabled(model, &mut qt::new_string(n)?)))
            .collect::<Result<Vec<_>, String>>()?;
        let urls: Vec<_> = c.urls.iter().map(|&u| string(base + u as usize)).collect();
        let (enrolled, notice) = (enrolled(model), notice(model));
        let settings = qt::settings(&keys, &[])?;
        let checked: Vec<_> = (names.iter().zip(&on))
            .filter_map(|(n, &on)| on.then_some(n))
            .collect();
        line(format_args!(
            "beta features: open {} rows, on {checked:?} enrolled {enrolled} notice {notice}",
            names.len()
        ));
        Ok(serde_json::json!({
            "names": names,
            "labels": labels,
            "text": text,
            "enabled": on,
            "enrolled": enrolled,
            "notice": notice,
            "urls": urls,
            "settings": settings,
        }))
    }
}
