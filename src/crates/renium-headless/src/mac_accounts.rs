//! Who is signed in to Mac Studio here. All sessions share one home, and the default account's
//! sign-in lies in its Library, as it always has. Each account beside it has a folder of its own, which
//! the sessions that work as this one have in that place. A note in each folder says whose it is, so
//! nothing here has to read a sign-in.
use crate::{Account, NEW};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

const NOTE: &str = "account.json";

/// Where `account` is signed in.
pub fn folder(home: &Path, account: Option<&Account>) -> PathBuf {
    match account {
        Some(a) if a.id == NEW.id => home.join("accounts/new"),
        Some(a) if !a.default => home.join(format!("accounts/{}", a.id)),
        _ => home.join("Library/HTTPStorages"),
    }
}

fn noted(folder: &Path) -> Option<(u64, String)> {
    let note: Value = serde_json::from_slice(&fs::read(folder.join(NOTE)).ok()?).ok()?;
    Some((note["id"].as_u64()?, note["name"].as_str()?.into()))
}

/// Everybody who is signed in: the number, the name, and whether Studio uses this one when it is not
/// told of any.
pub fn all(home: &Path) -> Vec<(u64, String, bool)> {
    let first = noted(&folder(home, None));
    let own = first.as_ref().map(|a| a.0);
    let others = fs::read_dir(home.join("accounts"));
    let others = others
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path());
    let others = others.filter(|path| *path != folder(home, Some(&NEW)));
    let others = others.filter_map(|path| noted(&path));
    let others = others.filter(|a| Some(a.0) != own);
    let first = first.into_iter().map(|(id, name)| (id, name, true));
    first
        .chain(others.map(|(id, name)| (id, name, false)))
        .collect()
}

/// Somebody is signed in who has opened no place since there are notes.
pub fn unknown(home: &Path) -> bool {
    let folder = folder(home, None);
    folder.join("studio.renium.headless.binarycookies").exists() && noted(&folder).is_none()
}

/// The open place says that `id` is signed in with what lies in `folder`. Returns the name.
pub fn note(folder: &Path, id: u64) -> String {
    if let Some((_, name)) = noted(folder).filter(|a| a.0 == id) {
        return name;
    }
    let url = format!("https://users.roblox.com/v1/users/{id}");
    let said = renium_fetch::text(&url).unwrap_or_default();
    let said: Value = serde_json::from_str(&said).unwrap_or_default();
    let name = said["name"].as_str().map_or(id.to_string(), str::to_owned);
    let _ = fs::write(
        folder.join(NOTE),
        json!({ "id": id, "name": name }).to_string(),
    );
    name
}

/// Who has just signed in, for an account beside the default when `apart`. That is for the default
/// where there is none yet or it is the same.
pub fn signed_in(home: &Path, apart: bool) -> Result<u64, String> {
    let (own, new) = (folder(home, None), folder(home, Some(&NEW)));
    let from = if apart { &new } else { &own };
    let (id, name) = noted(from).ok_or("Studio did not say who signed in")?;
    if apart {
        let default = noted(&own).map_or(!unknown(home), |a| a.0 == id);
        let to = folder(home, Some(&Account { id, name, default }));
        let moved = || -> std::io::Result<()> {
            fs::create_dir_all(&to)?;
            for entry in fs::read_dir(&new)?.flatten() {
                // Its folders are caches, and the account can have them already.
                let moved = fs::rename(entry.path(), to.join(entry.file_name()));
                moved.or_else(|e| entry.file_type()?.is_dir().then_some(()).ok_or(e))?;
            }
            fs::remove_dir_all(&new)
        };
        moved().map_err(|e| format!("keeping the sign-in: {e}"))?;
    }
    Ok(id)
}

#[test]
fn an_account_goes_beside_the_default_and_replaces_only_itself() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let (own, new) = (folder(home, None), folder(home, Some(&NEW)));
    let cookies = "studio.renium.headless.binarycookies";
    let add = |id: u64, sign_in: &str| {
        fs::create_dir_all(&new).unwrap();
        fs::write(new.join(cookies), sign_in).unwrap();
        let note = json!({ "id": id, "name": format!("user{id}") });
        fs::write(new.join(NOTE), note.to_string()).unwrap();
        assert_eq!(signed_in(home, true).unwrap(), id);
        assert!(!new.exists());
    };
    let says = |folder: &Path| fs::read_to_string(folder.join(cookies)).unwrap();
    add(1, "a");
    add(2, "b");
    add(2, "c");
    add(1, "d");
    assert_eq!(says(&own), "d");
    assert_eq!(says(&home.join("accounts/2")), "c");
    let all = all(home);
    assert_eq!(all, [(1, "user1".into(), true), (2, "user2".into(), false)]);
    // Signed in by a Rodium without notes: nobody knows yet who that is.
    fs::remove_file(own.join(NOTE)).unwrap();
    add(3, "e");
    assert_eq!(says(&own), "d");
}
