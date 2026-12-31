//! Our own newer builds. A list that only our key can sign names them. The newest one that fits is
//! put beside the build in use, as `DIR/BUILDS/N`; the next start takes it from there.
use super::*;
use ed25519_dalek::{Signature, VerifyingKey};
use serde_json::Value;
use sha2::Sha256;

const FEED: &str = include_str!("../feed.txt");

/// The folder with those builds. Renium Studio, which counts its own, uses the same data folder.
pub const BUILDS: &str = "builds-headless";

pub fn configured() -> bool {
    FEED.lines().any(|l| !l.starts_with('#') && !l.is_empty())
}

/// What this system takes of a build, and the folder each part goes to.
#[cfg(windows)]
const PARTS: [(&str, &str); 1] = [("programs", "")];
#[cfg(target_os = "linux")]
const PARTS: [(&str, &str); 2] = [("linux", ""), ("programs", "app")];
#[cfg(target_os = "macos")]
const PARTS: [(&str, &str); 2] = [("mac", ""), ("programs", "app")];

/// For the build, its copy of Studio, and what the person does meanwhile.
const ROOM: u64 = 3 << 30;

fn bytes<const N: usize>(hex: &str) -> Option<[u8; N]> {
    let mut out = [0; N];
    let (pairs, []) = hex.trim().as_bytes().as_chunks::<2>() else {
        return None;
    };
    if pairs.len() != N {
        return None;
    }
    for (out, pair) in out.iter_mut().zip(pairs) {
        *out = u8::from_str_radix(str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(out)
}

/// The builds a list names, when one of `keys` signed it. Its first line is the signature of the rest.
fn signed<'a>(feed: &str, mut keys: impl Iterator<Item = &'a str>) -> Result<Vec<Value>> {
    let (signature, list) = feed.split_once('\n').unwrap_or_default();
    let ours = bytes(signature).is_some_and(|s| {
        let signature = Signature::from_bytes(&s);
        keys.any(|k| {
            let key = bytes(k).and_then(|k| VerifyingKey::from_bytes(&k).ok());
            key.is_some_and(|k| k.verify_strict(list.as_bytes(), &signature).is_ok())
        })
    });
    ensure!(ours, "the list of new builds is not signed by us");
    Ok(serde_json::from_str(list)?)
}

fn number(version: &str) -> Vec<u32> {
    let parts = version.split('.');
    parts.map(|n| n.parse().unwrap_or_default()).collect()
}

/// The newest build above `own` that is there for this system, works with `studio` or an older one,
/// and has not failed here.
fn choose<'a>(
    list: &'a [Value],
    required: &[(&str, &str)],
    own: u32,
    studio: &[u32],
    failed: impl Fn(u32) -> bool,
) -> Option<(u32, &'a Value)> {
    let builds = list
        .iter()
        .filter_map(|b| Some((b["build"].as_u64()? as u32, b)));
    builds
        .filter(|(n, b)| {
            *n > own
                && required.iter().all(|(part, _)| b[part].is_object())
                && number(b["studio"].as_str().unwrap_or_default()).as_slice() <= studio
                && !failed(*n)
        })
        .max_by_key(|(n, _)| *n)
}

/// What a build on Linux and the Mac holds beside its system part.
#[cfg(unix)]
const REST: [&str; 6] = [
    "app",
    "engine",
    "ready",
    "tried",
    "worked",
    "worked-headless",
];

/// The files of `from`, but for `rest`, in `into` as well, without a second place on the disk.
#[cfg(unix)]
fn link(from: &Path, into: &Path, rest: &[&str]) -> Result<()> {
    fs::create_dir_all(into)?;
    for entry in fs::read_dir(from)? {
        let (entry, to) = entry.map(|e| (e.path(), into.join(e.file_name())))?;
        if rest.iter().any(|r| entry.ends_with(r)) || entry.extension() == Some("sum".as_ref()) {
            continue;
        }
        if entry.is_dir() && !entry.is_symlink() {
            link(&entry, &to, &[])?;
        } else if fs::symlink_metadata(&to).is_err() {
            fs::hard_link(entry, to)?;
        }
    }
    Ok(())
}

/// Looks for a build newer than the one in `have`, for a person whose Studio is `studio`. Returns its
/// number once it lies complete in `DIR/BUILDS/N`. `say` hears as in `fetch`.
pub fn update(
    dir: &Path,
    have: &Path,
    studio: &str,
    say: &dyn Fn(u64, u64, bool),
) -> Result<Option<u32>> {
    download_build(dir, have, studio, say, &PARTS, "WindowsStudio64")
}

/// The native Mac kit is independent of the Wine-based desktop package.
#[cfg(target_os = "macos")]
pub fn native_update(dir: &Path, kit: &Path, studio: &str) -> Result<Option<u32>> {
    download_build(
        dir,
        kit,
        studio,
        &|_, _, _| {},
        &[("mac-arm64", "")],
        "MacStudio",
    )
}

fn download_build(
    dir: &Path,
    have: &Path,
    studio: &str,
    say: &dyn Fn(u64, u64, bool),
    required: &[(&str, &str)],
    platform: &str,
) -> Result<Option<u32>> {
    let mut lines = FEED
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty());
    let Some(address) = lines.next() else {
        return Ok(None);
    };
    // Without a number somebody compiled it, and wants to keep it.
    let own = have.join(required[required.len() - 1].1).join("build.txt");
    let Some(own) = fs::read_to_string(own)
        .ok()
        .and_then(|n| n.trim().parse().ok())
    else {
        return Ok(None);
    };
    let list = signed(&text(&format!("{address}feed"))?, lines)?;
    // What Roblox gives everybody is a Studio this person can have, too.
    let studio =
        number(studio).max(newest_for(platform).map_or(Vec::new(), |o| number(&o.version)));
    let builds = dir.join(BUILDS);
    let failed = |n: u32| builds.join(n.to_string()).join("unfit").exists();
    let Some((build, parts)) = choose(&list, required, own, &studio, failed) else {
        return Ok(None);
    };
    fs::create_dir_all(&builds)?;
    // Another window may be fetching it: then it is there afterwards.
    let lock = File::create(builds.join("lock"))?;
    lock.lock()?;
    let target = builds.join(build.to_string());
    if target.is_dir() {
        return Ok(Some(build));
    }
    let half = target.with_extension("part");
    for old in fs::read_dir(&builds)?.flatten().map(|e| e.path()) {
        if old != half && old.extension().is_some_and(|e| e == "part") {
            let _ = fs::remove_dir_all(old);
        }
    }
    fs::create_dir_all(&half)?;
    if let Some(free) = free(&half)
        && free < ROOM
    {
        bail!(NoRoom(ROOM - free, half));
    }
    let size = |name: &str| parts[name]["size"].as_u64().unwrap_or_default();
    let (total, done) = (
        required.iter().map(|(name, _)| size(name)).sum(),
        Arrived::new(0),
    );
    let fetch = || -> Result<()> {
        for &(name, folder) in required {
            let text = |key: &str| parts[name][key].as_str().context("the list is incomplete");
            let (file, sum) = (text("file")?, text("sha256")?);
            // Beside each part lies its sum: an earlier try, or the build in use, may have it already.
            let note = |dir: &Path| dir.join(format!("{name}.sum"));
            let has = |dir: &Path| fs::read_to_string(note(dir)).is_ok_and(|s| s == sum);
            if has(&half) {
                done.bytes.fetch_add(size(name), Relaxed);
                continue;
            }
            #[cfg(unix)]
            if folder.is_empty() && has(have) {
                link(have, &half, &REST)?;
                fs::write(note(&half), sum)?;
                done.bytes.fetch_add(size(name), Relaxed);
                continue;
            }
            let zip = half.join(format!("{name}.zip"));
            done.bytes.fetch_add(len(&zip), Relaxed);
            load(&format!("{address}{file}"), size(name), &zip, &done)?;
            check::<Sha256>(&zip, sum)?;
            unzip(&zip, &half.join(folder))?;
            fs::remove_file(zip)?;
            fs::write(note(&half), sum)?;
        }
        Ok(())
    };
    thread::scope(|s| {
        let work = s.spawn(fetch);
        while !work.is_finished() {
            done.tell(total, say);
        }
        work.join().unwrap()
    })?;
    settle(&half, &target)?;
    Ok(Some(build))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn only_a_list_signed_with_one_of_our_keys_counts() {
        let [first, spare, other] = [1, 2, 3].map(|n| SigningKey::from_bytes(&[n; 32]));
        let keys = [&first, &spare].map(|k| hex(k.verifying_key().as_bytes()));
        let keys = || keys.iter().map(String::as_str);
        let list = r#"[{"build": 7}]"#;
        let by = |key: &SigningKey| hex(&key.sign(list.as_bytes()).to_bytes());
        for key in [&first, &spare] {
            assert_eq!(
                signed(&format!("{}\n{list}", by(key)), keys())
                    .unwrap()
                    .len(),
                1
            );
        }
        for bad in [
            format!("{}\n{list}", by(&other)),
            format!("{}\n{list} ", by(&first)),
            format!("{}\n{list}", &by(&first)[2..]),
            format!("\u{e9}\n{list}"),
            list.into(),
            String::new(),
        ] {
            assert!(signed(&bad, keys()).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_newest_build_that_fits_is_taken() {
        let part = r#""programs": {}, "linux": {}, "mac": {}"#;
        let list = format!(
            r#"[{{"build": 7, "studio": "0.750.0.1", {part}}},
                {{"build": 8, "studio": "0.751.0.1", {part}}},
                {{"build": 9, "studio": "0.1000.0.1", {part}}},
                {{"build": 10, "studio": "0.750.0.1", "mac-arm64": {{}}}}]"#
        );
        let list: Vec<Value> = serde_json::from_str(&list).unwrap();
        let take = |own, studio, failed: u32| {
            choose(&list, &PARTS, own, &number(studio), |n| n == failed).map(|(n, _)| n)
        };
        let mac = choose(
            &list,
            &[("mac-arm64", "")],
            6,
            &number("0.751.0.7511598"),
            |_| false,
        );
        assert_eq!(mac.map(|(n, _)| n), Some(10));
        assert_eq!(take(6, "0.751.0.7511598", 0), Some(8));
        assert_eq!(take(6, "0.751.0.7511598", 8), Some(7));
        assert_eq!(take(6, "0.750.0.9", 0), Some(7));
        assert_eq!(take(8, "0.751.0.7511598", 0), None);
        assert_eq!(take(8, "0.1000.0.1", 0), Some(9));
    }
}
