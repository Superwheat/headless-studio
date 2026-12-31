//! Studio can spend 18 seconds compiling one 20 MB plugin script when a place opens and again
//! in each test process. Keep expensive compilations on disk across launches of that Studio.
use super::Key;
use crate::speed::Speed;
use std::fs::{self, File};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

/// Nobody looks for the file of a shorter text.
const TEXT: usize = 1 << 18;
const LONG: Duration = Duration::from_millis(250);
/// Of more files the ones go that were not used for the longest time.
const MOST: usize = 16;

/// A shared installation may be read-only. In that case keep the files with the user.
fn folders(key: Key) -> &'static [PathBuf] {
    if !long(key) {
        return &[];
    }
    static FOLDERS: OnceLock<Vec<PathBuf>> = OnceLock::new();
    FOLDERS.get_or_init(|| {
        let engine = std::env::current_exe()
            .ok()
            .map(|p| p.with_file_name("compiled"));
        let user = std::env::var_os("LOCALAPPDATA")
            .map(|p| PathBuf::from(p).join(r"ReniumStudio\compiled"));
        engine.into_iter().chain(user).collect()
    })
}

fn sum(code: &[u8]) -> [u8; 8] {
    let mut hash = DefaultHasher::new();
    code.hash(&mut hash);
    hash.finish().to_le_bytes()
}

fn name((hash, length): Key) -> String {
    format!("{hash:016x}-{length:x}")
}

/// Whether there can be a file for this script.
pub fn long((_, length): Key) -> bool {
    length >= TEXT && Speed::PluginBytecode.on()
}

pub fn there(key: Key) -> bool {
    folders(key)
        .iter()
        .any(|folder| folder.join(name(key)).exists())
}

pub fn find(key: Key) -> Option<Vec<u8>> {
    folders(key).iter().find_map(|folder| read(folder, key))
}

/// True when the script need not be in memory.
pub fn keep(key: Key, code: &[u8], took: Duration) -> bool {
    took >= LONG
        && folders(key)
            .iter()
            .any(|folder| write(folder, key, code).is_ok())
}

fn read(folder: &Path, key: Key) -> Option<Vec<u8>> {
    let path = folder.join(name(key));
    let mut code = fs::read(&path).ok()?;
    let end = code.len().checked_sub(8)?;
    if code[end..] != sum(&code[..end]) {
        let _ = fs::remove_file(path);
        return None;
    }
    let used = File::options().write(true).open(path);
    let _ = used.and_then(|file| file.set_modified(SystemTime::now()));
    code.truncate(end);
    Some(code)
}

fn write(folder: &Path, key: Key, code: &[u8]) -> std::io::Result<()> {
    fs::create_dir_all(folder)?;
    let part = folder.join(format!("{}-{}.part", name(key), std::process::id()));
    let mut file = File::create_new(&part)?;
    let written = file
        .write_all(code)
        .and_then(|()| file.write_all(&sum(code)));
    drop(file);
    if let Err(e) = written.and_then(|()| fs::rename(&part, folder.join(name(key)))) {
        let _ = fs::remove_file(part);
        return Err(e);
    }
    let mut files: Vec<_> = fs::read_dir(folder)?
        .flatten()
        .filter_map(|file| {
            // Only completed scripts. Another engine may still be writing a .part file.
            let file_name = file.file_name();
            let (hash, size) = file_name.to_str()?.split_once('-')?;
            if hash.len() != 16 || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            usize::from_str_radix(size, 16).ok()?;
            Some((file.metadata().ok()?.modified().ok()?, file.path()))
        })
        .collect();
    files.sort_unstable();
    for (_, old) in files.iter().rev().skip(MOST) {
        let _ = fs::remove_file(old);
    }
    Ok(())
}

#[test]
fn a_kept_script_comes_back_whole_or_not_at_all() {
    let folder = std::env::temp_dir().join(format!("renium-compiled-{}", std::process::id()));
    let read = |n| read(&folder, (n, TEXT));
    fs::create_dir_all(&folder).unwrap();
    let writing = folder.join(format!("{}-123.part", name((99, TEXT))));
    File::create(&writing)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH)
        .unwrap();
    for n in 0..20 {
        write(&folder, (n, TEXT), &[n as u8; 100]).unwrap();
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(n);
        let file = File::options()
            .write(true)
            .open(folder.join(name((n, TEXT))));
        file.unwrap().set_modified(at).unwrap();
    }
    assert_eq!(read(19), Some(vec![19; 100]));
    assert!(writing.exists());
    assert_eq!((read(3), read(4)), (None, Some(vec![4; 100])));
    fs::write(folder.join(name((19, TEXT))), [19; 108]).unwrap();
    assert_eq!(read(19), None);
    assert!(!folder.join(name((19, TEXT))).exists());
    fs::remove_dir_all(folder).unwrap();
}
