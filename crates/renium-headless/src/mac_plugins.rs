use super::{Duration, ENDED, Engine, Instant, LOOK, NOW, PlayMode, Value, ended, fs, json};
use renium_headless::listen;
use renium_headless::plugins::{self, Plugins, Press};
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char};
use std::io::{self, Read, Write};
use std::os::macos::fs::MetadataExt;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileExt, symlink};
use std::path::{Path, PathBuf};

/// Where Studio finds local plugins in the session's home.
pub(super) const LOCAL: &str = "Documents/Roblox/Plugins";
pub(super) type Copied = HashMap<PathBuf, (u64, std::time::SystemTime)>;

/// Why a request ends early that Studio cannot answer yet.
const WORKS_ON: &str = "a plugin works on";

// studio.sb lets Studio at the file or folder that a token of the first kind
// names, and for the second at the files beside it from which it makes a new one.
const FILE: &CStr = c"com.renium.files";
const BESIDE: &CStr = c"com.renium.beside";
unsafe extern "C" {
    fn sandbox_extension_issue_file(
        class: *const c_char,
        path: *const c_char,
        flags: u32,
    ) -> *mut c_char;
}

fn access_token(kind: &CStr, path: &Path) -> io::Result<String> {
    let path = CString::new(path.as_os_str().as_bytes())?;
    let token = unsafe { sandbox_extension_issue_file(kind.as_ptr(), path.as_ptr(), 0) };
    if token.is_null() {
        return Err(io::Error::last_os_error());
    }
    let text = unsafe { CStr::from_ptr(token) }
        .to_string_lossy()
        .into_owned();
    unsafe { libc::free(token.cast()) };
    Ok(text)
}

fn access_tokens(path: &Path) -> io::Result<Vec<String>> {
    let mut tokens = vec![access_token(FILE, path)?];
    if path.is_file() {
        tokens.push(access_token(BESIDE, path.parent().unwrap())?);
    }
    Ok(tokens)
}

fn model(on: &str) -> &'static str {
    match on {
        "edit" => "Edit",
        "server" => "PlayServer",
        _ => "PlayClient",
    }
}

/// The items of a menu as control.mm tells them: a number, the text, whether it can be chosen, whether it
/// is checked, and the items of the menu behind it.
fn menu(items: &Value) -> Value {
    let item = |m: &Value| {
        plugins::item(
            0,
            m[0].as_u64().unwrap() as usize,
            m[1].as_str().unwrap(),
            m[2] == true,
            m[3].as_bool(),
            m[4].is_array().then(|| menu(&m[4])),
        )
    };
    items.as_array().unwrap().iter().map(item).collect()
}

// Where Studio keeps what plugins save with SetSetting, a file for each setting.
const SETTINGS: &str = "rbx-storage/p36";

// Ordinary Studio's folder of local plugins, the one where each account has its
// plugins from the store, and its data. Our tests bring their own.
fn user_folders() -> Option<[PathBuf; 3]> {
    if let Some(dir) = std::env::var_os("RENIUM_ISOLATE_DIR") {
        let dir = PathBuf::from(dir);
        return dir
            .is_absolute()
            .then(|| [dir.join("Plugins"), dir.clone(), dir]);
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let roblox = home.join("Documents/Roblox");
    let data = home.join("Library/Roblox");
    let named = renium_ipc::named_plugins_dir(&data);
    Some([
        named.unwrap_or_else(|| roblox.join("Plugins")),
        roblox,
        data,
    ])
}

// What plugins saved in the private home before moves along, unless ordinary
// Studio has the same setting.
fn link_settings(own: &Path, to: &Path) -> io::Result<()> {
    if let Ok(old) = fs::read_link(own) {
        if !old.is_symlink() {
            for file in fs::read_dir(old).into_iter().flatten() {
                let file = file?;
                let to = to.join(file.file_name());
                if to.exists() {
                    fs::remove_file(file.path())?;
                } else {
                    fs::rename(file.path(), to)?;
                }
            }
        }
        fs::remove_file(own)?;
    }
    symlink(to, own)
}

// Of a file that somebody locked in Finder the copy would be locked too, and never go.
pub(super) fn own_copy(from: &Path, to: &Path) -> io::Result<()> {
    fs::copy(from, to)?;
    let flags = to.metadata()?.st_flags();
    let free = flags & !(libc::UF_IMMUTABLE | libc::UF_APPEND);
    if free != flags {
        let to = CString::new(to.as_os_str().as_bytes())?;
        // SAFETY: a terminated name.
        if unsafe { libc::chflags(to.as_ptr(), free) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

// Studio searches subfolders too, but nothing hidden. What it cannot read keeps no other plugin away.
fn plugin_files(dir: &Path, failed: &mut Vec<(PathBuf, io::Error)>) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            failed.push((dir.into(), e));
            return files;
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_name().as_bytes().starts_with(b".") {
            continue;
        }
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            files.extend(plugin_files(&path, failed));
        } else if path.is_file()
            && let Some(kind) = path.extension()
            && ["lua", "rbxm", "rbxmx"]
                .iter()
                .any(|k| kind.eq_ignore_ascii_case(k))
        {
            files.push(path);
        }
    }
    files
}

// The folder of each account that has been signed in.
fn store_folders(roblox: &Path) -> Vec<(PathBuf, PathBuf)> {
    let accounts = fs::read_dir(roblox).into_iter().flatten().flatten();
    accounts
        .map(|a| PathBuf::from(a.file_name()))
        .filter(|a| a.to_str().is_some_and(|a| a.parse::<u64>().is_ok()))
        .map(|a| (roblox.join(&a).join("InstalledPlugins"), a))
        .filter(|(folder, _)| folder.is_dir())
        .collect()
}

impl Engine {
    // Studio gets copies of the local plugins, since ours have to lie beside them. They take no space of
    // their own on APFS. Each test reads the folder anew, so before it comes what changed since.
    pub(super) fn copy_plugins(&mut self) {
        let Some((from, copied)) = &mut self.local else {
            return;
        };
        let folder = self.home.join(LOCAL);
        let mut failed = Vec::new();
        let mut now = HashMap::new();
        for file in plugin_files(from, &mut failed) {
            let name = file.strip_prefix(&*from).unwrap().to_owned();
            let to = folder.join(&name);
            let had = copied.get(&name);
            // One of the same name is ours or was given with --plugin.
            if had.is_none() && to.exists() {
                continue;
            }
            let copy = || {
                let info = file.metadata()?;
                let version = (info.len(), info.modified()?);
                if had != Some(&version) {
                    fs::create_dir_all(to.parent().unwrap())?;
                    let part = to.with_extension("part");
                    own_copy(&file, &part)?;
                    fs::rename(part, &to)?;
                }
                io::Result::Ok(version)
            };
            match copy() {
                Ok(version) => {
                    now.insert(name, version);
                }
                Err(e) => failed.push((file, e)),
            }
        }
        for gone in copied.keys().filter(|name| !now.contains_key(*name)) {
            let _ = fs::remove_file(folder.join(gone));
        }
        *copied = now;
        // What somebody replaces or removes just then is not there, as in ordinary Studio.
        failed.retain(|(_, e)| e.kind() != io::ErrorKind::NotFound);
        for (file, e) in failed {
            let text = format!("{} was not loaded as a plugin: {e}", file.display());
            self.print(json!({"level":"warning", "from":"headless", "text":text}));
        }
    }

    // What Studio reads and writes for each account stays where it is.
    pub(super) fn add_user_plugins(&mut self) -> io::Result<()> {
        let local = &self.home.join(LOCAL);
        let settings = self.home.join("Library/Roblox").join(SETTINGS);
        let Some([plugins, roblox, data]) = user_folders() else {
            if settings.is_symlink() {
                fs::remove_file(settings)?;
            }
            return Ok(());
        };
        // Studio can migrate the old list when Roblox returns an empty one.
        let list = Path::new("InstalledPlugins/PluginMetadata.json");
        if plugins.join(list).is_file() {
            fs::create_dir_all(local.join("InstalledPlugins"))?;
            own_copy(&plugins.join(list), &local.join(list))?;
        }
        self.local = Some((plugins, HashMap::new()));
        self.copy_plugins();
        let roblox = fs::canonicalize(&roblox).unwrap_or(roblox);
        for (folder, account) in store_folders(&roblox) {
            let own = self.home.join("Documents/Roblox").join(account);
            fs::create_dir(&own)?;
            symlink(folder, own.join("InstalledPlugins"))?;
        }
        self.studio.env("RENIUM_PLUGINS", &roblox);
        // Without ordinary Studio's data there is nothing to share.
        if data.is_dir() {
            let to = data.join(SETTINGS);
            fs::create_dir_all(&to)?;
            link_settings(&settings, &fs::canonicalize(to)?)?;
        }
        Ok(())
    }

    // The Studio sandbox never needs access to a caller's home directory.
    pub fn offer_files(&mut self, files: &[Value]) -> Result<(), String> {
        let stage = tempfile::tempdir_in(&self.home).map_err(|e| e.to_string())?;
        let mut open = Vec::new();
        let out = stage.path().join("out");
        fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        for (i, file) in files.iter().enumerate() {
            let file = file.as_str().ok_or("files must be paths")?;
            if file.contains('\n') {
                return Err("a file name cannot contain a newline".into());
            }
            let path = Path::new(file);
            let name = path.file_name().ok_or("a file name is required")?;
            let dir = stage.path().join(i.to_string());
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let staged = dir.join(name);
            if path.is_file() {
                own_copy(path, &staged).map_err(|e| format!("{}: {e}", path.display()))?;
            }
            open.push(staged);
        }
        let save = out.join(open[0].file_name().unwrap());
        let part = stage.path().join("files.json");
        let offer = json!({"open":open, "save":save, "from":files});
        fs::write(&part, offer.to_string())
            .and_then(|_| fs::rename(part, self.home.join("files.json")))
            .map_err(|e| e.to_string())?;
        self.selection = Some(stage);
        Ok(())
    }

    /// Every process of Studio that starts from now on may use these.
    fn keep_access(&self, tokens: &[String]) -> io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.home.join("access"))?;
        tokens
            .iter()
            .try_for_each(|token| writeln!(file, "{token}"))
    }

    /// Should this program be killed, Studio writes the note beside the port for it, `tellCopy` in studio.m.
    pub(super) fn leave_note(&self) {
        let tokens = || {
            let file = listen::NOTE.get()?;
            let folder = fs::canonicalize(file.parent()?).ok()?;
            let name = file.file_name()?.to_str()?;
            let files = [folder.join(name), folder.join(format!("{name}.part"))];
            Some(files.map(|file| access_token(FILE, &file).unwrap_or_default()))
        };
        listen::leave_note(
            &self.home,
            json!({ "place": self.place, "tokens": tokens() }),
        );
    }

    /// Studio remembers which files a plugin may use, and does not ask again.
    pub(super) fn remember_access(&self) -> io::Result<()> {
        let grants = "Library/Roblox/LocalStorage/VirtualFileSystem/grants";
        for grant in fs::read_dir(self.home.join(grants)).into_iter().flatten() {
            let text = fs::read(grant?.path()).unwrap_or_default();
            let grant: Value = serde_json::from_slice(&text).unwrap_or_default();
            // It may be gone by now.
            if let Some(path) = grant["realPath"].as_str()
                && let Ok(tokens) = access_tokens(Path::new(path))
            {
                self.keep_access(&tokens)?;
            }
        }
        Ok(())
    }

    /// What a plugin may keep working with has to be the files themselves, not copies.
    fn open_sandbox(&self) -> io::Result<()> {
        let path = self.home.join("files.json");
        if !path.exists() {
            return Ok(());
        }
        let mut offer: Value = serde_json::from_slice(&fs::read(&path)?)?;
        let files = offer["from"].as_array().into_iter().flatten();
        let files = files.filter_map(|file| fs::canonicalize(file.as_str()?).ok());
        let files: Vec<_> = files.collect();
        let mut tokens = Vec::new();
        for file in &files {
            tokens.extend(access_tokens(file)?);
        }
        self.keep_access(&tokens)?;
        offer["tokens"] = json!(tokens);
        offer["open"] = json!(files);
        fs::write(path, offer.to_string())
    }

    pub fn finish_files(&mut self, files: &Value, success: bool) -> Result<(), String> {
        if fs::remove_file(self.home.join("cancelled")).is_ok() {
            self.print(json!({"level":"warning", "from":"studio",
                "text":"A plugin asked for a file and got none. Supply `files` with the request."}));
        }
        let Some(stage) = self.selection.take() else {
            return Ok(());
        };
        let unused = fs::remove_file(self.home.join("files.json")).is_ok();
        let used = fs::remove_file(self.home.join("selected.json")).is_ok();
        let path = Path::new(files[0].as_str().unwrap_or_default());
        let name = path.file_name().unwrap_or_default();
        let saved = stage.path().join("out").join(name);
        if unused && success {
            self.print(json!({"level":"warning","from":"headless",
                "text":"No file dialog opened. The supplied `files` were unused."}));
        } else if used && !saved.is_file() {
            // Studio reads a File lazily. A plugin can hold it until the session ends.
            let _ = stage.keep();
        } else if used && success {
            return super::Shot::deliver(&saved, path);
        }
        Ok(())
    }

    // Every process of a test runs the plugins. With separate players a request
    // without `on` means those in Edit, even though game requests default to a client.
    pub(super) fn plugin_on(&self) -> &'static str {
        match self.playing {
            Some(PlayMode::Run) => "server",
            Some(PlayMode::Solo) if self.server_view => "server",
            Some(PlayMode::Solo) => "client",
            _ => "edit",
        }
    }

    fn panels(&mut self, on: &str, timeout: Duration) -> Result<Plugins, String> {
        let rows = self.evaluate(json!({"panels":true}), Some(on), timeout, None)?;
        let mut state = Plugins::default();
        for row in rows.as_array().into_iter().flatten() {
            state
                .panels
                .insert(row["id"].as_str().unwrap().into(), row.clone());
        }
        Ok(state)
    }

    pub(super) fn open_panel(
        &mut self,
        name: &str,
        on: &str,
        timeout: Duration,
    ) -> Result<Value, String> {
        self.once_there(Instant::now() + timeout, |engine, left| {
            let mut state = engine.panels(on, left)?;
            let id = state.panel(name, model(on))?;
            Ok(state.panels.remove(&id).unwrap())
        })
    }

    // What plugins show can come a moment after what somebody did, and later on a
    // busy computer. A test's plugins, too, start some moments after it. Until then
    // Studio shows the Edit buttons, disabled, and the test has no panels.
    fn once_there<T>(
        &mut self,
        end: Instant,
        mut look: impl FnMut(&mut Self, Duration) -> Result<T, String>,
    ) -> Result<T, String> {
        let logs = self.home.join("Library/Logs/Roblox");
        let mut last = self.acted;
        loop {
            let now = Instant::now();
            match look(self, end.saturating_duration_since(now)) {
                Err(_) if plugins::may_appear(&mut last, end, Some(&logs), |_| true) => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                result => return result,
            }
        }
    }

    // The Studio dock owns the Metal viewport. It has the plugin's title, and
    // its Qt object name begins as the ID does, with the panel's side.
    pub fn panel(
        &mut self,
        name: &str,
        on: Option<&str>,
        timeout: Duration,
    ) -> Result<String, String> {
        let panel = self.open_panel(name, on.unwrap_or(self.plugin_on()), timeout)?;
        let (side, _) = panel["id"].as_str().unwrap().split_once('_').unwrap();
        match panel["title"].as_str() {
            Some(title) if !title.is_empty() => Ok(format!("{side}_{title}")),
            _ => Err("the panel has no title".into()),
        }
    }

    /// What Studio's boxes say, which nobody sees. As on Windows, one about what a plugin may do waits
    /// for `press`, and any other gets the answer that Return gives.
    pub(super) fn read_boxes(&mut self) {
        let mut all = vec![("edit".to_owned(), 0)];
        all.extend(self.peers.iter().cloned());
        if self.begins || !self.stands.is_empty() {
            // A test's server or player can have something to say before it is one, such as that
            // Roblox no longer takes this Studio.
            let coming = self.programs().map(|pid| ("studio".to_owned(), pid));
            all.extend(coming.filter(|(_, pid)| !self.peers.iter().any(|peer| peer.1 == *pid)));
        }
        for (on, pid) in all {
            let file = self.directory(pid).join("boxes");
            let taken = file.with_extension("read");
            if fs::rename(file, &taken).is_err() {
                continue;
            }
            // Studio can still be writing into it, and has the lock until it is done.
            let mut said = String::new();
            let _ = fs::File::open(taken).and_then(|mut taken| {
                taken.lock_shared()?;
                taken.read_to_string(&mut said)
            });
            for line in said.lines() {
                match serde_json::from_str::<Value>(line).unwrap_or_default() {
                    Value::Null => self.boxes.retain(|(of, _)| *of != pid),
                    mut told => match told.get_mut("stands") {
                        Some(at) => self.stand(pid, at.take()),
                        None => self.boxed(pid, &on, &told),
                    },
                }
            }
        }
    }

    /// Where a script of a test stands still in this process, or null once none does.
    fn stand(&mut self, pid: u32, mut at: Value) {
        if let Some(error) = at["error"].as_str() {
            at["error"] = error.trim().into();
        }
        let before = self.stands.extract_if(.., |s| s.0 == pid).next();
        if !at.is_null() && !ended(pid) {
            let since = before.map_or_else(Instant::now, |s| s.1);
            self.stands.push((pid, since, at));
        }
        self.tell_stands();
    }

    pub(super) fn tell_stands(&self) {
        let mut now = NOW.lock().unwrap();
        let Some(now) = now.as_object_mut() else {
            return;
        };
        now.remove("stands");
        if let Some((pid, _, at)) = self.stands.first() {
            let mut at = at.clone();
            // One that stands from its first line on has not said what it is.
            if let Some((name, _)) = self.peers.iter().find(|p| p.1 == *pid && p.1 != 0) {
                at["on"] = name.as_str().into();
            }
            now.insert("stands".into(), at);
        }
    }

    /// Where a script has stood still for a moment, in any process or in this one. A game that lets its
    /// scripts go on by itself does so at once.
    pub(super) fn stood(&self, pid: Option<u32>) -> Option<String> {
        let mut stands = self.stands.iter();
        let (_, since, at) = stands.find(|s| pid.is_none_or(|pid| pid == s.0))?;
        (since.elapsed() >= LOOK * 2).then(|| plugins::stands(at))
    }

    /// Yes to every question whether to stop a script.
    pub(super) fn end_scripts(&mut self) {
        let asked = (self.boxes).extract_if(.., |(_, asked)| asked["running"] == true);
        for (pid, _) in asked.collect::<Vec<_>>() {
            let _ = self.answer_box(pid, 0);
        }
    }

    /// Nobody waits any more for a command that works on and on, and it keeps Studio from everything else.
    pub(super) fn end_commands(&mut self) -> bool {
        let asked = (self.boxes).extract_if(.., |(_, asked)| asked["command"] == true);
        let long: Vec<_> = asked.collect();
        for (pid, _) in &long {
            let _ = self.answer_box(*pid, 0);
        }
        !long.is_empty()
    }

    /// Scripts have less time once a test is to stop, and none of them stands still any more. Studio itself
    /// learns of that only when the step that one of them holds up is over.
    pub(super) fn tell_stop(&self, stops: bool) {
        for pid in self.programs().chain([0]) {
            let path = self.directory(pid).join("activity");
            if let Ok(activity) = fs::OpenOptions::new().write(true).open(path) {
                let _ = activity.write_at(&[stops as u8], 2);
            }
        }
    }

    fn boxed(&mut self, pid: u32, on: &str, told: &Value) {
        if self.stopping && told["running"] == true {
            let _ = self.answer_box(pid, 0);
            return;
        }
        let of = |key: &str| told[key].as_array().into_iter().flatten();
        let texts = of("text").filter_map(Value::as_str);
        let said: Vec<_> = texts.map(plugins::plain).collect();
        let said = said.join("\n").trim().replace('\n', ": ");
        // On Windows Studio ends a command after ten seconds. Here it can go on while somebody waits for it.
        if told["running"] == true && said.starts_with("Long Running Command") {
            self.boxes.push((pid, json!({"command":true})));
            // What waits for Studio to take its code waits for an older command.
            if !self.commands || self.bar.is_some() {
                self.end_commands();
            }
            return;
        }
        let labels: Vec<_> = of("buttons")
            .filter_map(Value::as_str)
            .map(|label| label.replace('&', ""))
            .collect();
        // Buttons that Qt named are no choice of Studio's own.
        let own = if told["standard"] == true {
            0
        } else {
            (1 << labels.len()) - 1
        };
        if let Some(mut asked) = plugins::question(&said, own, &labels) {
            if told["running"] == true {
                asked["running"] = true.into();
            }
            let (one, on) = (labels.join(", "), plugins::there(on));
            let text = format!("{said} (`press` one of {one}{on})");
            self.print(json!({"level":"warning", "from":"studio", "text":text}));
            self.boxes.push((pid, asked));
            return;
        }
        self.print(json!({"level":"warning", "from":on, "text":said}));
        let default = told["default"].as_i64().unwrap_or(-1);
        let only = labels.len() == 1 && default < 0;
        let _ = self.answer_box(pid, if only { 0 } else { default });
    }

    /// Press this button of the box in front, or close it with -1.
    fn answer_box(&mut self, pid: u32, button: i64) -> io::Result<()> {
        let home = self.directory(pid);
        let part = home.join("answer.part");
        fs::write(&part, button.to_string())?;
        fs::rename(part, home.join("answer"))?;
        if pid == 0 {
            self.resting = false;
        }
        let activity = fs::OpenOptions::new()
            .write(true)
            .open(home.join("activity"))?;
        activity.write_all_at(&[0], 0)
    }

    /// A line of the output, or what a plugin asks of Studio's window for assets, or how that ended.
    pub(super) fn told(&mut self, side: &str, mut line: Value) {
        if line["asked"].is_object() {
            let text = match plugins::asset(&line["asked"], side) {
                Ok((asked, text)) => {
                    self.asked.push((side.to_owned(), asked));
                    text
                }
                Err(text) => text,
            };
            line = json!({"level":"warning", "from":"studio", "text":text});
        } else if line["dialogs"].is_object() {
            let mut shown = Plugins::default();
            shown.dialogs(&line["dialogs"].to_string());
            if self.asks(side, side) {
                // Sides in one process all tell the same.
                let apart = matches!(self.playing, Some(PlayMode::Server { .. }));
                self.access.retain(|(of, _)| apart && of != side);
                let asked = shown.access.map(|asked| (side.to_owned(), asked));
                self.access.extend(asked);
            }
            return;
        } else if line["dialog"].is_string() {
            line = json!({"level":"error", "from":"studio", "text":line["dialog"]});
        } else if !line["stored"].is_null() {
            self.stored = line["stored"].take();
            return;
        } else if line["uploaded"].is_object() {
            let answer = line["uploaded"].take();
            line = plugins::saved_line(&answer);
            if answer["request"] == self.uploaded.0 {
                self.uploaded.1 = Some(answer);
            }
        }
        self.print(line);
    }

    /// Whether what is asked on `side` can be answered for `on`: a test's questions hide those in Edit,
    /// and separate players have their own.
    fn asks(&self, side: &str, on: &str) -> bool {
        match self.playing {
            None => true,
            Some(PlayMode::Server { .. }) => self.target(Some(on)).is_ok_and(|(of, _)| of == side),
            Some(_) => side != "edit",
        }
    }

    /// Answer what a plugin asked last of Studio's window for assets.
    fn answer(&mut self, on: &str, how: Value, end: Instant) -> Result<(), String> {
        let last = self.asked.iter().rposition(|(side, _)| self.asks(side, on));
        let (side, _) = self.asked.remove(last.ok_or("nothing is asked any more")?);
        let left = end.saturating_duration_since(Instant::now());
        self.evaluate(json!({"asset":how}), Some(&side), left, None)?;
        Ok(())
    }

    /// Put what a plugin wants to save on Roblox, as `how` says.
    fn upload(&mut self, on: &str, how: &Value, end: Instant) -> Result<Value, String> {
        let mut job = plugins::submit(how);
        self.uploaded = (self.uploaded.0 + 1, None);
        job["request"] = self.uploaded.0.into();
        self.answer(on, job, end)?;
        loop {
            if let Some(answer) = self.uploaded.1.take() {
                return plugins::saved(&answer).map(|_| answer.clone());
            }
            self.step(end).map_err(|e| match &*e {
                "timed out" => plugins::STILL_SAVING.into(),
                _ => e,
            })?;
        }
    }

    /// Studio's question about a plugin that works on and on, which keeps this process from everything else.
    fn works_on(&self, pid: u32) -> Option<&Value> {
        let mut boxes = self.boxes.iter();
        boxes.find_map(|(of, asked)| (*of == pid && asked["running"] == true).then_some(asked))
    }

    pub fn busy(&self) -> Option<String> {
        if let Some(why) = self.stood(None) {
            return Some(why);
        }
        let all = self.peers.iter().map(|(_, pid)| *pid);
        let asked = std::iter::once(0)
            .chain(all)
            .find_map(|pid| self.works_on(pid));
        plugins::busy(asked?)
    }

    /// A `press` gives the question as soon as it is there.
    pub(super) fn leave_press(&self) -> Result<(), String> {
        if self
            .pressing
            .is_some_and(|pid| self.works_on(pid).is_some())
        {
            return Err(WORKS_ON.into());
        }
        Ok(())
    }

    fn controls(&mut self, on: &str, timeout: Duration) -> Result<Plugins, String> {
        let end = Instant::now() + timeout;
        let pid = self.target(Some(on))?.1;
        self.read_boxes();
        if let Some(asked) = self.works_on(pid).cloned() {
            let mut state = Plugins::default();
            if self.shown.0 == pid {
                state = self.shown.1.clone();
            }
            state.asked = vec![asked];
            return Ok(state);
        }
        // Solo shares one toolbar. Its actions belong to the side with the command bar.
        if self.playing == Some(PlayMode::Solo) && self.server_view != (on == "server") {
            self.evaluate(
                json!({"activate":timeout.as_secs_f64()}),
                Some(on),
                timeout,
                None,
            )?;
        }
        let r = self.editor_on(pid, json!({"commands":true}), end)?;
        let mut state = self.panels(on, end.saturating_duration_since(Instant::now()))?;
        for (id, b) in r["buttons"].as_object().unwrap() {
            let button = plugins::button(
                id,
                b[0].as_str().unwrap(),
                b[1].as_str().unwrap(),
                b[2] == true,
                b[3] == true,
            );
            state.buttons.insert(id.clone(), (model(on).into(), button));
        }
        let asked = self.asked.iter().filter(|(side, _)| self.asks(side, on));
        state.asked = asked.map(|(_, asked)| asked.clone()).collect();
        self.read_boxes();
        let boxes = self.boxes.iter().filter(|(of, _)| *of == pid);
        state.asked.extend(boxes.map(|(_, asked)| asked.clone()));
        let access = self.access.iter().find(|(side, _)| self.asks(side, on));
        state.access = access.map(|(_, asked)| asked.clone());
        if r["menu"][0].is_array() {
            state.menu = menu(&r["menu"]);
        }
        self.shown = (pid, state.clone());
        Ok(state)
    }

    pub fn manage_plugin(&mut self, job: Value, timeout: Duration) -> Result<Value, String> {
        self.evaluate(json!({"manage":job}), Some("edit"), timeout, None)
    }

    pub fn plugins(&mut self, on: Option<&str>, timeout: Duration) -> Result<Value, String> {
        let on = on.unwrap_or(self.plugin_on());
        let mut state = self.controls(on, timeout)?;
        for file in plugin_files(&self.home.join(LOCAL), &mut Vec::new()) {
            if file.ends_with("ReniumHeadless.lua") || file.ends_with("ReniumHeadlessPid.lua") {
                continue;
            }
            let id = format!("user_{}", file.file_name().unwrap().to_string_lossy());
            state
                .list
                .push(json!({"id":id, "name":file.file_stem().unwrap().to_string_lossy(), "enabled":true}));
        }
        for (asset, about) in self.stored.as_object().into_iter().flatten() {
            let id = format!("cloud_{asset}");
            let name = about["Name"].as_str().unwrap_or(&id);
            state
                .list
                .push(json!({"id":id, "name":name, "enabled":about["Enabled"] != false}));
        }
        Ok(state.listed(model(on)))
    }

    pub fn press(
        &mut self,
        name: &str,
        how: &Value,
        on: Option<&str>,
        timeout: Duration,
    ) -> Result<Value, String> {
        let on = on.unwrap_or(self.plugin_on());
        let pressed = self.press_on(name, how, on, timeout);
        self.pressing = None;
        match pressed {
            Err(e) if e == WORKS_ON => Ok(self.controls(on, Duration::ZERO)?.shown(model(on))),
            pressed => pressed,
        }
    }

    fn press_on(
        &mut self,
        name: &str,
        how: &Value,
        on: &str,
        timeout: Duration,
    ) -> Result<Value, String> {
        let end = Instant::now() + timeout;
        let left = || end.saturating_duration_since(Instant::now());
        let pid = self.target(Some(on))?.1;
        let (mut state, press) = self.once_there(end, |engine, left| {
            let state = engine.controls(on, left)?;
            let press = state.press(name, model(on))?;
            Ok((state, press))
        })?;
        if Instant::now() >= end {
            return Err("timed out before pressing the button".into());
        }
        let mut saved = Value::Null;
        let runs = self.works_on(pid).is_some();
        // Whatever else is pressed, a plugin that works on comes first.
        self.pressing = (!runs || matches!(press, Press::Answer(_))).then_some(pid);
        match press {
            Press::Asset(id) => {
                self.answer(on, json!({"op":"close","id":id}), end)?;
                Value::Null
            }
            Press::Save => {
                saved = self.upload(on, how, end)?;
                Value::Null
            }
            Press::Answer(at) => {
                let last = self
                    .boxes
                    .iter()
                    .rposition(|(of, _)| *of == pid)
                    .ok_or("nothing is asked any more")?;
                self.answer_box(pid, at.into()).map_err(|e| e.to_string())?;
                self.boxes.remove(last);
                if runs && at == 1 {
                    // The plugin keeps Studio. Only its dialog can acknowledge
                    // the answer, by taking the file it read.
                    let file = self.directory(pid).join("answer");
                    while file.try_exists().map_err(|e| e.to_string())? {
                        self.step_for(end, 10)?;
                        if ended(pid) {
                            return Err(ENDED.into());
                        }
                    }
                    state.asked.clear();
                    return Ok(state.shown(model(on)));
                }
                Value::Null
            }
            Press::Button(id) => self.editor_on(pid, json!({"press":true,"button":id}), end)?,
            Press::Item(_, at) => self.editor_on(pid, json!({"press":true,"item":at}), end)?,
            Press::Panel(id, open) => {
                if state.menu.is_array() {
                    self.editor_on(pid, json!({"press":true}), end)?;
                }
                self.evaluate(
                    json!({"panels":true,"toggle":id,"open":open}),
                    Some(on),
                    left(),
                    None,
                )?
            }
            Press::Access(response) => {
                let at = self.access.iter().position(|(side, _)| self.asks(side, on));
                let (side, _) = self.access.remove(at.ok_or("nothing is asked any more")?);
                let how = serde_json::from_str::<Value>(&response).unwrap();
                self.open_sandbox().map_err(|e| e.to_string())?;
                self.evaluate(json!({"asset":&how}), Some(&side), left(), None)?;
                // Studio opens its file dialog some steps later.
                let opened = |home: &Path| {
                    home.join("selected.json").exists() || home.join("cancelled").exists()
                };
                let till = end.min(Instant::now() + Duration::from_secs(5));
                while how["selected"] == true && !opened(&self.home) && Instant::now() < till {
                    self.evaluate(json!({"settle":true}), Some(&side), left(), None)?;
                }
                Value::Null
            }
        };
        // The action queues the plugin callback. Let Studio deliver it before listing the result.
        self.evaluate(json!({"settle":true}), Some(on), left(), None)?;
        let mut shown = self.controls(on, left())?.shown(model(on));
        for (of, to) in [("id", "asset"), ("issues", "issues")] {
            if !saved[of].is_null() {
                shown[to] = saved[of].take();
            }
        }
        Ok(shown)
    }
}
