//! Roblox makes a version of a place as soon as everybody has left its session of Team Create. For
//! more than a minute it can still begin the next session with the version before, and within some
//! 15 s it often does. That session lacks the last changes, and its end makes that the newest
//! version. So the window notes when it leaves a session, and whatever opens the place soon after
//! waits. What such a session still lacks, its `versions` tell. Where nobody else can edit the place,
//! the version that it lacks is restored. A session without changes makes a version too, and the next
//! one doesn't have to wait for it: `same` tells that it lacks nothing.
use serde_json::Value;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};
use std::{fs, io};

/// From the beginning of a session, and from its end.
const BEGAN: Duration = Duration::from_secs(20);
const LEFT: Duration = Duration::from_secs(12);
/// Longer than Roblox begins a session with the version before.
const QUIET: Duration = Duration::from_secs(180);

fn folder() -> Option<PathBuf> {
    match cfg!(target_os = "macos") {
        true => Some(std::env::home_dir()?.join("Library/Caches/Renium/Team")),
        false => Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"ReniumStudio\Team")),
    }
}

/// A session of `place` with changes ends now. The time of an empty file is when the next one may
/// begin.
pub fn ends(place: u64, began: SystemTime) -> io::Result<()> {
    let Some(folder) = folder() else {
        return Ok(());
    };
    fs::create_dir_all(&folder)?;
    for old in fs::read_dir(&folder)?.flatten() {
        let time = old.metadata().and_then(|m| m.modified());
        // What a place lacks is of use until it is opened again.
        let kept = old.path().extension().is_some();
        if !kept && time.is_ok_and(|time| time < SystemTime::now()) {
            let _ = fs::remove_file(old.path());
        }
    }
    let until = (began + BEGAN).max(SystemTime::now() + LEFT);
    fs::File::create(folder.join(place.to_string()))?.set_modified(until)
}

/// How long the next session of `place` has to wait.
pub fn rest(place: u64) -> Option<Duration> {
    let until = fs::metadata(folder()?.join(place.to_string())).and_then(|m| m.modified());
    let rest = until.ok()?.duration_since(SystemTime::now()).ok()?;
    // The clock can have been set back.
    (rest <= BEGAN).then_some(rest)
}

/// A session of `place` in which nothing was changed ends now. It began with the version `same[0]`,
/// and the newest one, `same[1]`, had the same content.
pub fn ends_unchanged(place: u64, same: [u64; 2]) -> io::Result<()> {
    let Some(folder) = folder() else {
        return Ok(());
    };
    fs::create_dir_all(&folder)?;
    fs::write(
        folder.join(place.to_string()),
        format!("{} {}", same[0], same[1]),
    )
}

/// What the last session of `place` noted there. The next one may change the place, so the note goes.
pub fn unchanged(place: u64) -> Option<[u64; 2]> {
    let note = folder()?.join(place.to_string());
    let text = fs::read_to_string(&note).ok()?;
    let (began, last) = text.split_once(' ')?;
    let left = fs::metadata(&note).and_then(|m| m.modified()).ok()?;
    fs::remove_file(&note).ok()?;
    (left.elapsed().ok()? < QUIET).then_some([began.parse().ok()?, last.parse().ok()?])
}

fn lacks_note(place: u64) -> Option<PathBuf> {
    Some(folder()?.join(format!("{place}.lacks")))
}

/// Notes the version of `place` that we are about to restore, or that nothing lacks. We can be ended
/// before it is there, and by then the outdated session has made the newest version.
pub fn set_lacks(place: u64, version: Option<u64>) {
    let Some(note) = lacks_note(place) else {
        return;
    };
    let _ = match version {
        Some(version) => fs::create_dir_all(note.parent().unwrap_or(&note))
            .and_then(|()| fs::write(&note, version.to_string())),
        None => fs::remove_file(&note),
    };
}

/// The version that was noted there.
pub fn lacks(place: u64) -> Option<u64> {
    fs::read_to_string(lacks_note(place)?).ok()?.parse().ok()
}

/// Whether a session with version `number` can still lack `version`, which was noted there. What was
/// restored has a number of its own that isn't in the list, whose first is `newest`. A `new` session
/// that lacks the newest version is repaired as any other.
pub fn lost(version: u64, number: u64, newest: u64, new: bool) -> bool {
    version != number && number <= newest && !(new && version == newest)
}

/// Where Roblox tells who is in the session of `place`. A server goes on for a while without an editor
/// that crashed, and still has what that one changed last. Roblox names the editor that long.
pub fn members_url(place: u64) -> String {
    format!(
        "https://develop.roblox.com/v1/places/{place}/teamcreate/active_session/members?limit=10"
    )
}

/// Whether nobody is, by the answer from there. Whoever joins then begins a new session.
pub fn empty(answer: &Value) -> Option<bool> {
    Some(answer["data"].as_array()?.is_empty())
}

/// Where Roblox tells whether `universe` has Team Create.
pub fn enabled_url(universe: &Value) -> String {
    format!("https://develop.roblox.com/v1/universes/{universe}/teamcreate")
}

/// Whether it was switched off, by the answer from there.
pub fn is_off(answer: &Value) -> bool {
    answer["isEnabled"] == false
}

/// A version that Roblox has of a place.
pub struct Version {
    pub number: u64,
    /// Who was in the session that made it.
    by: Vec<u64>,
}

/// Where Roblox tells the last versions of `place`. It knows a new one at once.
pub fn versions_url(place: u64) -> String {
    format!("https://apis.roblox.com/place-version-history-api/v1/{place}/history?pageSize=10")
}

/// The answer from there, newest first.
pub fn versions(answer: &Value) -> Option<Vec<Version>> {
    let number = |v: &Value| v.as_u64().or_else(|| v.as_str()?.parse().ok());
    let version = |v: &Value| {
        Some(Version {
            number: number(&v["version"])?,
            by: v["contributors"]
                .as_array()?
                .iter()
                .map(number)
                .collect::<Option<_>>()?,
        })
    };
    answer["placeVersions"]
        .as_array()?
        .iter()
        .map(version)
        .collect()
}

/// The version that the end of `me`'s session made after `last`, unless anybody else took part in what
/// was made since then.
pub fn own_end(versions: &[Version], last: u64, me: u64) -> Option<u64> {
    let mut newer = versions.iter().take_while(|v| v.number > last);
    let end = newer.next()?;
    (newer.next().is_none() && end.by.iter().all(|&user| user == me)).then_some(end.number)
}

/// Whether `number` has the content of the newest version: the last session, `unchanged`, was `me`'s,
/// and nothing but its end made one since.
pub fn same(versions: &[Version], number: u64, unchanged: [u64; 2], me: u64) -> bool {
    let [began, last] = unchanged;
    let newest = versions.first().map_or(0, |v| v.number);
    number >= began && (newest <= last || own_end(versions, last, me).is_some())
}

/// Where Roblox tells who besides its owner has rights to `universe`.
pub fn rights_url(universe: u64) -> String {
    format!("https://develop.roblox.com/v2/universes/{universe}/permissions")
}

/// Whether nobody else can edit it, by the answer from there. Whoever can might join between a last
/// look at a session and its end.
pub fn unshared(answer: &Value) -> bool {
    let rights = answer["data"].as_array();
    rights.is_some_and(|rights| rights.iter().all(|right| right["action"] == "Play"))
}

/// A request to there makes `version` the newest again. The published version stays the same, and so
/// does a session that is running. The new version isn't in the list.
pub fn restore_url(place: u64, version: u64) -> String {
    format!(
        "https://develop.roblox.com/v1/assets/{place}/revert-version?assetVersionNumber={version}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nobody_elses_version_is_replaced() {
        let end = |rows: &[(u64, &[u64])]| {
            let rows = rows
                .iter()
                .map(|(number, by)| json!({ "version": number.to_string(), "contributors": by }));
            let answer = json!({ "placeVersions": rows.collect::<Vec<_>>() });
            own_end(&versions(&answer).unwrap(), 7, 1)
        };
        assert_eq!(end(&[(8, &[1]), (7, &[1, 2])]), Some(8));
        assert_eq!(end(&[(7, &[1]), (6, &[1])]), None);
        assert_eq!(end(&[(8, &[1, 2]), (7, &[1])]), None);
        assert_eq!(end(&[(9, &[1]), (8, &[2]), (7, &[1])]), None);
        let same = |rows: &[(u64, &[u64])], number| {
            let by = |&(number, by): &(u64, &[u64])| Version {
                number,
                by: by.to_vec(),
            };
            let rows: Vec<_> = rows.iter().map(by).collect();
            super::same(&rows, number, [6, 7], 1)
        };
        assert!(same(&[(8, &[1]), (7, &[1, 2])], 6));
        assert!(same(&[(7, &[2]), (6, &[1])], 6));
        assert!(!same(&[(8, &[1]), (7, &[1]), (5, &[1])], 5));
        assert!(!same(&[(8, &[1, 2]), (7, &[1])], 7));
        assert!(!same(&[(9, &[1]), (8, &[1]), (7, &[1])], 7));
        assert!(versions(&json!({ "placeVersions": [{ "version": "8" }] })).is_none());
        assert!(versions(&json!({ "errors": [] })).is_none());
    }

    #[test]
    fn what_an_ended_repair_left_is_noticed() {
        // The outdated session made version 8, or goes on.
        assert!(lost(7, 8, 8, true));
        assert!(lost(7, 6, 7, false));
        // It made none, so the repair begins again.
        assert!(!lost(7, 6, 7, true));
        // The session has it, by its own number or as what was restored.
        assert!(!lost(7, 7, 7, true));
        assert!(!lost(7, 9, 8, true));
    }

    #[test]
    fn an_answer_we_do_not_know_changes_nothing() {
        assert_eq!(empty(&json!({ "data": [] })), Some(true));
        assert_eq!(empty(&json!({ "data": [{ "id": 1 }] })), Some(false));
        assert_eq!(empty(&json!({ "errors": [] })), None);
        assert!(unshared(&json!({ "data": [] })));
        for (right, alone) in [("Play", true), ("Edit", false)] {
            let answer = json!({ "data": [{ "userId": 2, "action": right }] });
            assert_eq!(unshared(&answer), alone);
        }
        assert!(!unshared(&json!({ "data": [{ "userId": 2 }] })));
        assert!(!unshared(&json!({ "errors": [] })));
    }
}
