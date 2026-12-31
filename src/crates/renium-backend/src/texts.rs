//! Studio makes two tables of its interface's 27,000 texts in every process, 14 MB, and asks them for
//! a thousand as it starts. `renium-prep` puts the texts in all of Studio's languages into one
//! read-only file for all engines, and the tables are never made.
use crate::{qt, signin::string_at, speed::Speed};
use memmap2::Mmap;
use std::ffi::{CStr, c_char, c_void};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

static PACK: OnceLock<Mmap> = OnceLock::new();
static LOAD: AtomicUsize = AtomicUsize::new(0);
static TRANSLATE: [AtomicUsize; 1] = [AtomicUsize::new(0)];
/// The translators that ask the file, and where the keys and the texts of their language begin in it.
static OURS: Mutex<Vec<(usize, [usize; 2])>> = Mutex::new(Vec::new());

pub fn install(base: usize, [load, prologue, translate]: [u32; 3]) {
    if load == 0 || !Speed::StudioText.on() {
        return;
    }
    let Some(pack) = crate::patch::open("studio-text.pack") else {
        return;
    };
    let _ = PACK.set(pack);
    // SAFETY: a function and a virtual one of the mapped host image, which have not run yet.
    unsafe {
        let hook = load_table as *const () as usize;
        crate::frame::detour(base + load as usize, prologue as usize, hook, &LOAD);
        let hook = translate_text as *const () as usize;
        crate::frame::replace_slots(base + translate as usize, [hook], &TRANSLATE);
    }
}

/// A new translator begins to read its table.
unsafe extern "C-unwind" fn load_table(
    translator: usize,
    tasks: usize,
    file: *const c_void,
    locale: usize,
    name: *const u8,
) -> usize {
    // SAFETY: the engine's own function with its own arguments.
    unsafe {
        let mut ours = OURS.lock().unwrap();
        ours.retain(|t| t.0 != translator);
        let language = match &*qt::borrowed(file) {
            ":/AllStringsUntranslated/AllStringsUntranslated.csv" => Some(String::new()),
            ":/AllStringsTranslated/studio_translations.csv" => {
                Some(string_at(name).to_lowercase().replace('_', "-"))
            }
            _ => None,
        };
        if let Some(table) = language.and_then(|l| table(PACK.get()?, &l)) {
            ours.push((translator, table));
            return 0;
        }
        drop(ours);
        type Load =
            unsafe extern "C-unwind" fn(usize, usize, *const c_void, usize, *const u8) -> usize;
        std::mem::transmute::<usize, Load>(LOAD.load(Relaxed))(
            translator, tasks, file, locale, name,
        )
    }
}

/// `StudioTranslator::translate`: a `QString`, null where the table does not have the key.
unsafe extern "C-unwind" fn translate_text(
    translator: usize,
    out: *mut *mut c_void,
    context: usize,
    key: *const c_char,
    other: usize,
    n: i32,
) -> usize {
    // SAFETY: the engine's own function with its own arguments.
    unsafe {
        let ours = OURS.lock().unwrap();
        let table = ours.iter().find(|t| t.0 == translator).map(|t| t.1);
        drop(ours);
        if let (Some(table), Some(pack)) = (table, PACK.get()) {
            let text: String = CStr::from_ptr(key)
                .to_bytes()
                .iter()
                .map(|&b| b as char)
                .collect();
            // Studio gives back nothing but spaces before it looks at the table.
            if !text.chars().all(char::is_whitespace) {
                *out = qt::nullable_string(find(pack, table, &text));
                return out as usize;
            }
        }
        type Translate = unsafe extern "C-unwind" fn(
            usize,
            *mut *mut c_void,
            usize,
            *const c_char,
            usize,
            i32,
        ) -> usize;
        std::mem::transmute::<usize, Translate>(TRANSLATE[0].load(Relaxed))(
            translator, out, context, key, other, n,
        )
    }
}

/// Whether `text` has what Studio says under `key` in its language. `english` is for a Studio whose
/// texts are not in our file.
pub fn says(text: &str, key: &str, english: &str) -> bool {
    let ours = OURS.lock().unwrap();
    let mut own = ours.iter().filter_map(|t| find(PACK.get()?, t.1, key));
    text.contains(english) || own.any(|own| text.contains(longest(own)))
}

/// Of a text with a place for something, `%1`, the longer part.
fn longest(text: &str) -> &str {
    let parts = text.split("%1").map(str::trim);
    parts.max_by_key(|p| p.len()).unwrap_or(text)
}

fn number(pack: &[u8], at: usize) -> Option<usize> {
    let at = pack.get(at..at + 4)?;
    Some(u32::from_le_bytes(at.try_into().ok()?) as usize)
}

/// How many strings the column at `at` has. It begins with where each of them begins and where the
/// last one ends.
fn count(pack: &[u8], at: usize) -> Option<usize> {
    (number(pack, at)? / 4).checked_sub(1)
}

fn string(pack: &[u8], at: usize, i: usize) -> Option<&str> {
    let [from, to] = [i, i + 1].map(|i| number(pack, at + 4 * i));
    std::str::from_utf8(pack.get(at + from?..at + to?)?).ok()
}

/// Where the keys and the texts of a language begin. The file has where its list of them begins.
fn table(pack: &[u8], language: &str) -> Option<[usize; 2]> {
    let list = number(pack, 0)?;
    (0..count(pack, list)?).find_map(|i| {
        let columns = string(pack, list, i)?.strip_prefix(language)?;
        let (keys, texts) = columns.strip_prefix(' ')?.split_once(' ')?;
        Some([keys.parse().ok()?, texts.parse().ok()?])
    })
}

fn find<'a>(pack: &'a [u8], [keys, texts]: [usize; 2], key: &str) -> Option<&'a str> {
    let (mut low, mut high) = (0, count(pack, keys)?);
    while low < high {
        let middle = (low + high) / 2;
        match string(pack, keys, middle)?.cmp(key) {
            std::cmp::Ordering::Equal => {
                return string(pack, texts, middle).filter(|t| !t.is_empty());
            }
            std::cmp::Ordering::Less => low = middle + 1,
            std::cmp::Ordering::Greater => high = middle,
        }
    }
    None
}

#[test]
fn a_text_is_found_by_its_whole_key() {
    fn add(pack: &mut Vec<u8>, strings: &[&str]) -> usize {
        let (begins, mut at) = (pack.len(), 4 * (strings.len() + 1));
        for s in strings.iter().chain([&""]) {
            pack.extend((at as u32).to_le_bytes());
            at += s.len();
        }
        pack.extend(strings.concat().bytes());
        begins
    }
    let mut pack = vec![0; 4];
    let keys = add(&mut pack, &["a", "ab", "b"]);
    let own = add(&mut pack, &["bc", "d", ""]);
    let turkish = add(&mut pack, &["", "\u{131}", "ef"]);
    let list = [format!(" {keys} {own}"), format!("tr-tr {keys} {turkish}")];
    let list = add(&mut pack, &list.each_ref().map(String::as_str));
    pack[..4].copy_from_slice(&(list as u32).to_le_bytes());
    let text = |language, key| find(&pack, table(&pack, language)?, key);
    assert_eq!(text("", "a"), Some("bc"));
    assert_eq!(text("", "ab"), Some("d"));
    assert_eq!(text("", "b"), None);
    assert_eq!(text("tr-tr", "a"), None);
    assert_eq!(text("tr-tr", "ab"), Some("\u{131}"));
    assert_eq!(text("tr-tr", "b"), Some("ef"));
    assert_eq!(text("tr-tr", "c"), None);
    assert_eq!(table(&pack, "tr"), None);
    assert_eq!(longest("It failed: %1"), "It failed:");
    assert_eq!(longest("%1 ile olmadı"), "ile olmadı");
}
