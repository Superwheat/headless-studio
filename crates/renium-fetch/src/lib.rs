//! Puts the Roblox Studio that Roblox offers into `DIR/Versions/version-…`, unchanged, straight from Roblox's own download
//! server, with Roblox's public settings in `DIR/ClientSettings`, where Studio's installer leaves them.
//! What a cut connection or a closed window leaves behind is used by the next call.
use anyhow::{Context, Result, bail, ensure};
use md5::{Digest, Md5};
use std::{
    cell::Cell,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

#[cfg_attr(windows, path = "winhttp.rs")]
#[cfg_attr(not(windows), path = "ureq.rs")]
mod http;
#[cfg(windows)]
pub mod proxy;
mod update;
#[cfg(target_os = "macos")]
pub use update::native_update;
pub use update::{BUILDS, configured, update};

const SERVER: &str = "https://setup.rbxcdn.com";
const SETTINGS: &str = "https://clientsettingscdn.roblox.com";

/// The folder each package goes to, as Studio's installer has it. The rest follow from their
/// names: content-sky is content/sky.
const FOLDERS: [(&str, &str); 20] = [
    ("RobloxStudio", ""),
    ("Libraries", ""),
    ("LibrariesQt5", ""),
    ("redist", ""),
    ("WebView2", ""),
    ("ApplicationConfig", "ApplicationConfig"),
    ("WebView2RuntimeInstaller", "WebView2RuntimeInstaller"),
    ("BuiltInPlugins", "BuiltInPlugins"),
    ("BuiltInStandalonePlugins", "BuiltInStandalonePlugins"),
    ("Plugins", "Plugins"),
    ("StudioFonts", "StudioFonts"),
    ("shaders", "shaders"),
    ("ssl", "ssl"),
    ("content-textures2", "content/textures"),
    ("content-textures3", "PlatformContent/pc/textures"),
    ("content-terrain", "PlatformContent/pc/terrain"),
    ("content-platform-fonts", "PlatformContent/pc/fonts"),
    (
        "content-platform-dictionaries",
        "PlatformContent/pc/shared_compression_dictionaries",
    ),
    ("content-api-docs", "content/api_docs"),
    ("extracontent-luapackages", "ExtraContent/LuaPackages"),
];

/// Attempts in a row at a file before a server that refuses it is believed.
const TRIES: u32 = 5;

/// How long a download waits for the connection to come back. A router that starts anew takes minutes.
const PATIENCE: Duration = Duration::from_secs(600);

/// Roblox could not be reached, or stopped answering.
#[derive(Debug)]
pub struct NoAnswer(pub String);

impl std::fmt::Display for NoAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no answer from {}", self.0)
    }
}

impl std::error::Error for NoAnswer {}

pub fn offline(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.is::<NoAnswer>())
}

pub fn full(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.is::<NoRoom>()
            || c.downcast_ref::<io::Error>()
                .is_some_and(|e| e.kind() == io::ErrorKind::StorageFull)
    })
}

/// The disk has not enough room for Studio.
#[derive(Debug)]
struct NoRoom(u64, PathBuf);

impl std::fmt::Display for NoRoom {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let gb = self.0 as f64 / 1e9;
        write!(f, "{gb:.1} GB more are needed for {}", self.1.display())
    }
}

impl std::error::Error for NoRoom {}

fn folder(package: &str) -> Result<String> {
    if let Some((_, f)) = FOLDERS.iter().find(|(p, _)| *p == package) {
        return Ok((*f).into());
    }
    let unknown = || format!("unknown package {package}");
    let (root, rest) = package.split_once('-').with_context(unknown)?;
    let root = match root {
        "content" => "content",
        "extracontent" => "ExtraContent",
        "studiocontent" => "StudioContent",
        _ => bail!(unknown()),
    };
    Ok(format!("{root}/{rest}"))
}

struct Package {
    name: String,
    md5: String,
    size: u64,
    unpacked: u64,
}

/// A person without internet is to hear of it soon, so this asks again for some seconds only.
fn text(url: &str) -> Result<String> {
    let busy = Cell::new(false);
    let ask = || {
        let (status, body) = http::get(url, 0)?;
        busy.set(status >= 500);
        ensure!(status == 200, "{status} for {url}");
        let mut text = String::new();
        body.take(16 << 20)
            .read_to_string(&mut text)
            .map_err(|_| NoAnswer(url.into()))?;
        Ok(text)
    };
    for pause in [1, 2, 4] {
        match ask() {
            Err(e) if offline(&e) || busy.get() => thread::sleep(Duration::from_secs(pause)),
            answer => return answer,
        }
    }
    ask()
}

/// Studio needs the experience even when a caller has only a place id.
pub fn universe(place: u64) -> Result<u64> {
    let url = format!("https://apis.roblox.com/universes/v1/places/{place}/universe");
    let answer: serde_json::Value = serde_json::from_str(&text(&url)?)?;
    answer["universeId"]
        .as_u64()
        .filter(|&id| id > 0)
        .with_context(|| format!("Roblox found no experience for place {place}"))
}

fn manifest(version: &str) -> Result<Vec<Package>> {
    let text = text(&format!("{SERVER}/{version}-rbxPkgManifest.txt"))?;
    let mut lines = text.lines().map(str::trim);
    ensure!(
        lines.next() == Some("v0"),
        "Roblox changed the list of Studio's packages"
    );
    let lines: Vec<_> = lines.filter(|l| !l.is_empty()).collect();
    let packages = lines.as_chunks::<4>().0.iter();
    packages
        .map(|p| {
            Ok(Package {
                name: p[0].into(),
                md5: p[1].into(),
                size: p[2].parse()?,
                unpacked: p[3].parse()?,
            })
        })
        .collect()
}

fn len(file: &Path) -> u64 {
    fs::metadata(file).map_or(0, |m| m.len())
}

/// What the loads that belong together have brought.
struct Arrived {
    bytes: AtomicU64,
    /// When the last of it came.
    last: Mutex<Instant>,
    /// One of them has failed, so the others need not wait for the connection.
    over: AtomicBool,
}

impl Arrived {
    fn new(bytes: u64) -> Self {
        Self {
            bytes: AtomicU64::new(bytes),
            last: Mutex::new(Instant::now()),
            over: AtomicBool::new(false),
        }
    }

    fn quiet(&self) -> Duration {
        self.last.lock().unwrap().elapsed()
    }

    /// `say` hears how many bytes of `total` are here, and whether the connection is gone for now.
    fn tell(&self, total: u64, say: &dyn Fn(u64, u64, bool)) {
        let done = self.bytes.load(Relaxed);
        let waits = done < total && self.quiet() > Duration::from_secs(5);
        say(done, total, waits);
        thread::sleep(Duration::from_millis(500));
    }
}

/// Loads what `file` still lacks.
fn rest(url: &str, size: u64, file: &Path, done: &Arrived) -> Result<()> {
    let have = len(file);
    if have == size {
        return Ok(());
    }
    let (status, from) = http::get(url, have)?;
    let (mut out, left) = match status {
        206 => (
            File::options().append(true).open(file)?,
            size.saturating_sub(have),
        ),
        200 => {
            done.bytes.fetch_sub(have, Relaxed);
            (File::create(file)?, size)
        }
        _ => bail!("{status} for {url}"),
    };
    let mut from = from.take(left);
    let mut buf = vec![0; 1 << 17];
    loop {
        let n = from.read(&mut buf).map_err(|_| NoAnswer(url.into()))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        done.bytes.fetch_add(n as u64, Relaxed);
        *done.last.lock().unwrap() = Instant::now();
    }
    ensure!(len(file) >= size, NoAnswer(url.into()));
    Ok(())
}

/// Loads `url` into `file`, going on after each cut.
fn load(url: &str, size: u64, file: &Path, done: &Arrived) -> Result<()> {
    let mut tries = 0;
    loop {
        let before = len(file);
        let Err(e) = rest(url, size, file, done) else {
            return Ok(());
        };
        // A full disk does not get better by trying again.
        if full(&e) {
            return Err(e);
        }
        tries = if len(file) > before { 1 } else { tries + 1 };
        let enough = match offline(&e) {
            true => done.quiet() > PATIENCE || done.over.load(Relaxed),
            false => tries >= TRIES,
        };
        if enough {
            return Err(e.context(format!("could not download {url}")));
        }
        thread::sleep(Duration::from_secs(1 << tries.min(3)));
    }
}

/// Whether `file` has this sum; a damaged one goes.
fn check<D: Digest + io::Write>(file: &Path, sum: &str) -> Result<()> {
    let (mut from, mut digest) = (File::open(file)?, D::new());
    io::copy(&mut from, &mut digest)?;
    drop(from);
    let have: String = (digest.finalize().iter())
        .map(|b| format!("{b:02x}"))
        .collect();
    if have != sum {
        fs::remove_file(file)?;
        bail!("{} arrived damaged", file.display());
    }
    Ok(())
}

/// Downloads a package of Studio and checks the sum Roblox's list gives.
fn download(version: &str, p: &Package, file: &Path, done: &Arrived) -> Result<()> {
    load(
        &format!("{SERVER}/{version}-{}", p.name),
        p.size,
        file,
        done,
    )?;
    check::<Md5>(file, &p.md5).inspect_err(|_| {
        done.bytes.fetch_sub(p.size, Relaxed);
    })
}

/// Any file with a known sum. One that is there and whole is not loaded again.
pub fn file(url: &str, size: u64, sha256: &str, file: &Path) -> Result<()> {
    load(url, size, file, &Arrived::new(0))?;
    check::<sha2::Sha256>(file, sha256)
}

/// The digest and the path of each file it makes in Studio's folder, a line for each.
fn unpack(p: &Package, file: &Path, into: &Path) -> Result<String> {
    let mut folder = folder(p.name.trim_end_matches(".zip"))?;
    let made = unzip(file, &into.join(&folder))?;
    if !folder.is_empty() {
        folder.push('/');
    }
    let line = |(name, sum)| format!("{sum}  {folder}{name}\n");
    Ok(made.into_iter().map(line).collect())
}

/// Several files at a time: a virus scanner holds up each one that is written, and some packages have thousands.
/// Returns their names and digests, for which nobody has to read, and the scanner to look at, them all again.
fn unzip(file: &Path, into: &Path) -> Result<Vec<(String, String)>> {
    let next = AtomicUsize::new(0);
    let work = || {
        let mut zip = zip::ZipArchive::new(io::BufReader::new(File::open(file)?))?;
        let count = zip.len();
        let mut all = Vec::new();
        loop {
            let i = next.fetch_add(1, Relaxed);
            if i >= count {
                return Ok(all);
            }
            let made = entry(zip.by_index(i)?, into);
            if made.is_err() {
                next.store(count, Relaxed);
            }
            all.extend(made.with_context(|| file.display().to_string())?);
        }
    };
    let workers = thread::available_parallelism().map_or(4, usize::from);
    thread::scope(|s| {
        let workers: Vec<_> = (0..workers.clamp(4, 16)).map(|_| s.spawn(work)).collect();
        let ends = workers.into_iter().map(|w| w.join().unwrap());
        let made = ends.collect::<Result<Vec<_>>>()?;
        Ok(made.into_iter().flatten().collect())
    })
}

struct Summed(File, sha2::Sha256);

impl Write for Summed {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = self.0.write(bytes)?;
        self.1.update(&bytes[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

fn entry(
    mut entry: zip::read::ZipFile<impl Read>,
    into: &Path,
) -> Result<Option<(String, String)>> {
    let name = entry.name().replace('\\', "/");
    let name = name.trim_start_matches('/');
    ensure!(
        !name.contains(':') && !name.split('/').any(|s| s == ".."),
        "bad path"
    );
    let path = into.join(name);
    if name.is_empty() || name.ends_with('/') {
        fs::create_dir_all(path)?;
        return Ok(None);
    }
    fs::create_dir_all(path.parent().unwrap())?;
    #[cfg(unix)]
    if entry.is_symlink() {
        let _ = fs::remove_file(&path);
        std::os::unix::fs::symlink(io::read_to_string(entry)?, path)?;
        return Ok(None);
    }
    let mut out = Summed(File::create(path)?, sha2::Sha256::new());
    io::copy(&mut entry, &mut out)?;
    #[cfg(unix)]
    if let Some(mode) = entry.unix_mode() {
        use std::os::unix::fs::PermissionsExt;
        out.0
            .set_permissions(fs::Permissions::from_mode(mode & 0o777))?;
    }
    Ok(Some((name.into(), format!("{:x}", out.1.finalize()))))
}

#[cfg(windows)]
fn free(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let dir: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    // SAFETY: a terminated path and one number to write; the other two are optional.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            dir.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(free)
}

#[cfg(not(windows))]
fn free(dir: &Path) -> Option<u64> {
    let disk = rustix::fs::statvfs(dir).ok()?;
    // Some file systems do not tell their size.
    (disk.f_blocks > 0).then_some(disk.f_bavail * disk.f_frsize)
}

fn install(version: &str, target: &Path, say: &dyn Fn(u64, u64, bool)) -> Result<()> {
    let mut packages = manifest(version)?;
    // First those with thousands of small files: a virus scanner needs longest for them, and would go on
    // long after the last byte is here.
    let small = ["textures", "scripts", "luapackages"];
    packages.sort_by_key(|p| !small.iter().any(|s| p.name.contains(s)));
    let part = target.with_extension("part");
    // Loads that were given up belong to a version Roblox no longer offers.
    for old in fs::read_dir(target.parent().unwrap())?.flatten() {
        if old.path() != part && old.path().extension().is_some_and(|e| e == "part") {
            let _ = fs::remove_dir_all(old.path());
        }
    }
    let zips = part.join(".zips");
    fs::create_dir_all(&zips)?;
    let ready = |p: &Package| zips.join(format!("{}.done", p.name));
    let total: u64 = packages.iter().map(|p| p.size).sum();
    let (before, left): (Vec<_>, Vec<_>) = packages.iter().partition(|p| ready(p).exists());
    let here: u64 = left.iter().map(|p| len(&zips.join(&p.name))).sum();
    let have = before.iter().map(|p| p.size).sum::<u64>() + here;
    // Everything unpacked, and beside it the downloads that are not here yet or, later, the engine's own files.
    let need = left.iter().map(|p| p.unpacked).sum::<u64>() + (1u64 << 30).saturating_sub(here);
    if let Some(free) = free(&part)
        && free < need
    {
        bail!(NoRoom(need - free, part));
    }
    let (done, queue, failed) = (
        Arrived::new(have),
        Mutex::new(left.iter().copied()),
        Mutex::new(None),
    );
    // Unpacking, which a virus scanner holds up, does not hold up the downloads.
    let (loaded, arrived) = mpsc::channel::<&Package>();
    let arrived = Mutex::new(arrived);
    let fail = |e| {
        done.over.store(true, Relaxed);
        failed.lock().unwrap().get_or_insert(e);
    };
    let load = |loaded: mpsc::Sender<_>| {
        while failed.lock().unwrap().is_none() {
            let Some(p) = queue.lock().unwrap().next() else {
                break;
            };
            let zip = zips.join(&p.name);
            let result =
                download(version, p, &zip, &done).or_else(|e| match offline(&e) || full(&e) {
                    true => Err(e),
                    false => download(version, p, &zip, &done),
                });
            match result {
                Ok(()) => drop(loaded.send(p)),
                Err(e) => fail(e),
            }
        }
    };
    let next = || arrived.lock().unwrap().recv();
    let unpack = || {
        while let Ok(p) = next()
            && failed.lock().unwrap().is_none()
        {
            let zip = zips.join(&p.name);
            let result = unpack(p, &zip, &part)
                .and_then(|sums| Ok(fs::write(ready(p), sums)?))
                .and_then(|()| Ok(fs::remove_file(&zip)?));
            if let Err(e) = result {
                fail(e);
            }
        }
    };
    let (load, unpack) = (&load, &unpack);
    thread::scope(|s| {
        let mut workers: Vec<_> = (0..2).map(|_| s.spawn(unpack)).collect();
        workers.extend((0..6).map(|_| {
            let loaded = loaded.clone();
            s.spawn(move || load(loaded))
        }));
        drop(loaded);
        while workers.iter().any(|w| !w.is_finished()) {
            done.tell(total, say);
        }
    });
    if let Some(e) = failed.into_inner().unwrap() {
        return Err(e);
    }
    // For renium-prep, which needs the digest of every file.
    let sums = packages.iter().map(|p| fs::read_to_string(ready(p)));
    let sums = sums.collect::<io::Result<String>>()?;
    fs::write(target.with_extension("sha256"), sums)?;
    fs::remove_dir_all(&zips)?;
    // Studio's installer writes this file itself.
    fs::write(
        part.join("AppSettings.xml"),
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r\n<Settings>\r\n\t<ContentFolder>content</ContentFolder>\r\n\t<BaseUrl>http://www.roblox.com</BaseUrl>\r\n</Settings>\r\n",
    )?;
    settle(&part, target)
}

/// A complete folder gets its name.
fn settle(part: &Path, target: &Path) -> Result<()> {
    // A virus scanner may still read what is new in it.
    let begun = Instant::now();
    while fs::rename(part, target).is_err() {
        if begun.elapsed() > Duration::from_secs(15) {
            return Ok(fs::rename(part, target)?);
        }
        thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// A Studio that Roblox offers.
pub struct Offer {
    /// `version-…`, as Roblox names its folder.
    pub folder: String,
    /// Its number, as in 0.751.0.7511598.
    pub version: String,
}

pub fn newest() -> Result<Offer> {
    newest_for("WindowsStudio64")
}

fn newest_for(platform: &str) -> Result<Offer> {
    let answer = text(&format!("{SETTINGS}/v2/client-version/{platform}"))?;
    let answer: serde_json::Value = serde_json::from_str(&answer)?;
    let of = |key: &str| {
        let value = answer[key].as_str();
        value.context("Roblox named no Studio version")
    };
    let folder = of("clientVersionUpload")?;
    let version = of("version")?;
    ensure!(
        folder
            .strip_prefix("version-")
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric()))
            && version.split('.').count() == 4
            && version
                .split('.')
                .all(|n| n.bytes().all(|b| b.is_ascii_digit()) && n.parse::<u32>().is_ok()),
        "Roblox named an invalid Studio version"
    );
    Ok(Offer {
        folder: folder.into(),
        version: version.into(),
    })
}

/// Roblox's public settings for Studio, which it otherwise writes itself at its first start.
pub fn settings(file: &Path) -> Result<()> {
    let settings = text(&format!("{SETTINGS}/v2/settings/application/PCStudioApp"))?;
    let settings: serde_json::Value = serde_json::from_str(&settings)?;
    let settings = &settings["applicationSettings"];
    ensure!(settings.is_object(), "Roblox gave no Studio settings");
    fs::create_dir_all(file.parent().unwrap())?;
    Ok(fs::write(file, settings.to_string())?)
}

/// `say` hears twice a second how many bytes of how many have arrived, and whether the connection is
/// gone for now. Returns Studio's folder.
pub fn fetch(dir: &Path, offer: &Offer, say: &dyn Fn(u64, u64, bool)) -> Result<PathBuf> {
    let name = offer.folder.strip_prefix("version-");
    ensure!(
        name.is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric())),
        "Roblox named no Studio version"
    );
    let target = dir.join("Versions").join(&offer.folder);
    thread::scope(|s| {
        let settings = s.spawn(|| settings(&dir.join("ClientSettings/StudioAppSettings.json")));
        if !target.is_dir() {
            fs::create_dir_all(dir.join("Versions"))?;
            install(&offer.folder, &target, say)?;
        }
        settings.join().unwrap()
    })?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::BufRead, net::TcpListener};

    /// Answers one request with the bytes from the asked one up to `end`, then hangs up.
    fn serve(line: &TcpListener, all: &[u8], end: usize) {
        let (mut to, _) = line.accept().unwrap();
        let asked = io::BufReader::new(to.try_clone().unwrap()).lines();
        let asked: Vec<_> = asked
            .map_while(|l| l.ok().filter(|l| !l.is_empty()))
            .collect();
        let from = asked.iter().find_map(|l| {
            let line = l.to_lowercase();
            let from = line.strip_prefix("range: bytes=")?.strip_suffix('-')?;
            from.parse::<usize>().ok()
        });
        let status = from.map_or("200 OK", |_| "206 Partial Content");
        let from = from.unwrap_or_default();
        let left = all.len() - from;
        write!(to, "HTTP/1.1 {status}\r\nContent-Length: {left}\r\n\r\n").unwrap();
        to.write_all(&all[from..end]).unwrap();
    }

    #[test]
    fn unpacking_tells_the_digest_of_every_file() {
        let dir = std::env::temp_dir().join(format!("renium-unpack-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (zip, texts) = (dir.join("x.zip"), ["", "one", "two"]);
        let mut to = zip::ZipWriter::new(File::create(&zip).unwrap());
        to.add_directory("empty", zip::write::SimpleFileOptions::default())
            .unwrap();
        for (i, text) in texts.iter().enumerate() {
            let name = format!("in\\{i}.txt");
            to.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            to.write_all(text.as_bytes()).unwrap();
        }
        to.finish().unwrap();
        let package = Package {
            name: "content-sky.zip".into(),
            md5: String::new(),
            size: 0,
            unpacked: 0,
        };
        let told = unpack(&package, &zip, &dir).unwrap();
        let mut told: Vec<&str> = told.lines().collect();
        told.sort_unstable_by_key(|line| line.split_once("  ").unwrap().1);
        let line = |(i, text): (usize, &&str)| {
            format!("{:x}  content/sky/in/{i}.txt", sha2::Sha256::digest(text))
        };
        assert_eq!(told, texts.iter().enumerate().map(line).collect::<Vec<_>>());
        let two = fs::read_to_string(dir.join("content/sky/in/2.txt"));
        assert_eq!(two.unwrap(), "two");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_load_goes_on_when_the_connection_is_back() {
        let dir = std::env::temp_dir().join(format!("renium-fetch-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("load");
        let all: Vec<u8> = (0..300_000u32).map(|n| (n % 251) as u8).collect();
        let line = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = line.local_addr().unwrap();
        let done = Arrived::new(0);
        thread::scope(|s| {
            let load = s.spawn(|| load(&format!("http://{at}/x"), 300_000, &file, &done));
            serve(&line, &all, 100_000);
            // Long enough that one attempt finds nobody.
            drop(line);
            thread::sleep(Duration::from_secs(3));
            serve(&TcpListener::bind(at).unwrap(), &all, all.len());
            load.join().unwrap().unwrap();
        });
        assert_eq!(done.bytes.load(Relaxed), 300_000);
        assert!(fs::read(&file).unwrap() == all);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_busy_server_is_asked_again() {
        let line = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = line.local_addr().unwrap();
        let asks = thread::spawn(move || text(&format!("http://{at}/x")));
        let (mut to, _) = line.accept().unwrap();
        let mut asked = io::BufReader::new(to.try_clone().unwrap()).lines();
        assert!(asked.any(|l| l.unwrap().is_empty()));
        to.write_all(b"HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .unwrap();
        drop((to, asked));
        serve(&line, b"news", 4);
        assert_eq!(asks.join().unwrap().unwrap(), "news");
    }
}
