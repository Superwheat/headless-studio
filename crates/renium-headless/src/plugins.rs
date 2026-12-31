//! What plugins show and Studio asks about them, as `plugins` tells it and `press` uses it
//! (docs/HEADLESS.md), with a window and without.
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// What each `--plugin` file is called in the session. Studio takes scripts only as `.lua`, and of two
/// files with one name it would have the last.
pub fn given(files: &[PathBuf]) -> Result<Vec<(&Path, String)>, String> {
    let mut all: Vec<(&Path, String)> = Vec::new();
    for file in files {
        let text = |part: Option<&std::ffi::OsStr>| part.unwrap_or_default().display().to_string();
        let mut kind = text(file.extension());
        match kind.to_ascii_lowercase().as_str() {
            "lua" | "rbxm" | "rbxmx" => {}
            "luau" => kind = "lua".into(),
            _ => {
                let file = file.display();
                return Err(format!(
                    "{file}: a plugin is a .lua, .luau, .rbxm or .rbxmx file"
                ));
            }
        }
        let whole = std::fs::canonicalize(file).map_err(|e| format!("{}: {e}", file.display()))?;
        if all
            .iter()
            .any(|(other, _)| std::fs::canonicalize(other).is_ok_and(|other| other == whole))
        {
            continue;
        }
        let stem = text(file.file_stem());
        let mut name = format!("{stem}.{kind}");
        for n in 2.. {
            if !all
                .iter()
                .any(|(_, other)| other.eq_ignore_ascii_case(&name))
            {
                break;
            }
            name = format!("{stem}-{n}.{kind}");
        }
        all.push((file, name));
    }
    Ok(all)
}

#[test]
fn every_given_plugin_has_a_name_that_studio_takes() {
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str| {
        let file = dir.path().join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "").unwrap();
        file
    };
    let files = [
        "a/Main.lua",
        "b/main.luau",
        "c/Main.lua",
        "a/Main.lua",
        "Own.RBXM",
    ]
    .map(file);
    let names: Vec<_> = given(&files).unwrap().into_iter().map(|g| g.1).collect();
    assert_eq!(names, ["Main.lua", "main-2.lua", "Main-3.lua", "Own.RBXM"]);
    assert!(given(&[file("notes.txt")]).is_err());
    assert!(given(&[dir.path().join("missing.lua")]).is_err());
}

fn fetching(path: &Path) -> io::Result<bool> {
    // A long-running game can print without end. Only a complete startup log
    // can tell us that a fetch started and has yet to finish.
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(1 << 20).read_to_end(&mut bytes)?;
    let log = String::from_utf8_lossy(&bytes);
    Ok(bytes.len() < 1 << 20
        && log.contains("PluginManagementFetch] Starting fetch of cloud")
        && !log.contains("PluginManagementFetch] Setting user's cloud plugins list")
        && !log.contains("PluginManagementFetch] User plugins metadata fetch failed"))
}

/// Give a missing control the usual five seconds, and another turn if Studio is still
/// fetching the list or permissions. InstalledPluginData is empty both then and for an
/// account without plugins. Only consult Studio's startup log on a miss past the grace.
pub fn may_appear(
    last: &mut Instant,
    end: Instant,
    logs: Option<&Path>,
    current: impl Fn(&Path) -> bool,
) -> bool {
    let now = Instant::now();
    if now >= end {
        return false;
    }
    if now.duration_since(*last) < Duration::from_secs(5) {
        return true;
    }
    let Some(files) = logs.and_then(|dir| dir.read_dir().ok()) else {
        return false;
    };
    *last = now;
    files.flatten().any(|entry| {
        let path = entry.path();
        // A test that ended during a fetch can never finish it.
        path.extension().is_some_and(|ext| ext == "log")
            && current(&path)
            && fetching(&path).unwrap_or(false)
    })
}

#[test]
fn a_missing_button_waits_for_the_store_but_not_past_the_request() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Studio.log");
    let now = Instant::now();
    let old = dir.path().join("Old.log");
    let wait = |end| {
        let mut last = now - Duration::from_secs(6);
        may_appear(&mut last, end, Some(dir.path()), |log| log != old)
    };
    let start = "[FLog::PluginManagementFetch] Starting fetch of cloud plugin info\n";
    let end = now + Duration::from_secs(10);
    std::fs::write(&old, start).unwrap();
    assert!(!wait(end));
    std::fs::write(&file, start).unwrap();
    assert!(wait(end));
    assert!(!wait(now));
    for done in [
        "Setting user's cloud plugins list",
        "User plugins metadata fetch failed",
    ] {
        std::fs::write(
            &file,
            format!("{start}[FLog::PluginManagementFetch] {done}"),
        )
        .unwrap();
        assert!(!wait(end));
    }
}

#[derive(Default, Clone)]
pub struct Plugins {
    pub list: Vec<Value>,
    /// By the name each has in the engine, with the DataModel it is of.
    pub buttons: BTreeMap<String, (String, Value)>,
    pub panels: BTreeMap<String, Value>,
    /// The items of a menu that waits for a choice.
    pub menu: Value,
    /// What Studio asks about plugins, with the answers there are; the last one first.
    pub asked: Vec<Value>,
    /// What a dialog of Studio itself asks.
    pub access: Option<Dialog>,
    /// The dialogs without a choice that are answered, until Studio puts them away.
    pub answered: Vec<Value>,
}

/// The question, and what Studio is told for each of its answers. Studio knows a dialog by its URI and
/// model, and the prompt for files also by its revision.
pub type Dialog = (Value, Vec<Value>);

/// What a name stands for.
pub enum Press {
    /// The button of Studio's box, counted from 0.
    Answer(u32),
    /// The asset a plugin gets, or 0.
    Asset(u64),
    /// Put on Roblox what a plugin wants to save there.
    Save,
    Access(String),
    /// Of the menu, the item.
    Item(u64, u32),
    /// It is to be open, or closed.
    Panel(String, bool),
    Button(String),
}

pub fn button(name: &str, text: &str, tooltip: &str, enabled: bool, checked: bool) -> Value {
    let mut button = json!({ "id": name.split('\u{1f}').next(), "text": text });
    if !tooltip.is_empty() && tooltip != text {
        button["tooltip"] = tooltip.into();
    }
    if !enabled {
        button["enabled"] = false.into();
    }
    if checked {
        button["checked"] = true.into();
    }
    button
}

pub fn panel(id: &str, title: &str, open: bool) -> Value {
    json!({ "id": id, "title": title, "open": open })
}

/// The `at`th item of a menu, with the `items` of the menu behind it.
pub fn item(
    menu: u64,
    at: usize,
    text: &str,
    enabled: bool,
    checked: Option<bool>,
    items: Option<Value>,
) -> Value {
    let mut item = json!({ "id": format!("menu:{menu}:{at}"), "text": text, "enabled": enabled });
    if let Some(checked) = checked {
        item["checked"] = checked.into();
    }
    if let Some(items) = items {
        item["items"] = items;
    }
    item
}

/// The first line of a box's text, without the HTML around and in it.
pub fn plain(text: &str) -> String {
    let line = text.split("</p>").next().unwrap_or_default();
    let line = line.split("<br>").next().unwrap_or_default();
    let line = match text.contains("</") {
        true => line
            .split('<')
            .map(|p| p.split_once('>').map_or(p, |p| p.1))
            .collect(),
        false => line.to_owned(),
    };
    line.replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Studio's box, if it is a question about a plugin: a choice of buttons with names of their own.
pub fn question(text: &str, buttons: u32, labels: &[impl AsRef<str>]) -> Option<Value> {
    if labels.len() < 2 || buttons != (1 << labels.len()) - 1 {
        return None;
    }
    let answers = labels.iter().enumerate();
    let answers = answers.map(|(i, l)| json!({ "id": format!("answer:{i}"), "text": l.as_ref() }));
    Some(json!({ "text": text, "answers": answers.collect::<Vec<_>>() }))
}

/// What a request hears that waits for a plugin which works on and on.
pub fn busy(asked: &Value) -> Option<String> {
    let text = asked["text"].as_str()?;
    Some(format!(
        "a plugin keeps Studio busy: {text} (`press` Yes or No)"
    ))
}

/// The same where a script of a test stands still, as `status` tells it.
pub fn stands(at: &Value) -> String {
    let script = at["script"].as_str().filter(|s| !s.is_empty());
    let (script, line) = (script.unwrap_or("a script"), &at["line"]);
    let why = match at["error"].as_str() {
        Some(error) => format!("the error {error:?}, where it is set to stop"),
        None => "a breakpoint".into(),
    };
    format!("the test stands still in {script}, line {line}, at {why}; `stop` ends it")
}

/// Studio's window in which a person picks an asset. One of a test goes with it (`end_test`).
pub fn pick(kind: &str, test: bool) -> Value {
    let cancel = if test { "asset:test" } else { "asset:0" };
    json!({ "text": format!("a plugin asks for the number of an {kind} on Roblox"),
        "answers": [{ "id": cancel, "text": "Cancel" }] })
}

/// Studio's window in which a person saves something to Roblox.
pub fn save(kind: &str, name: &str, test: bool) -> Value {
    let mut asked = pick(kind, test);
    asked["text"] = format!("a plugin wants to save {name:?} to Roblox ({kind})").into();
    let answers = asked["answers"].as_array_mut().unwrap();
    answers.insert(0, json!({ "id": "asset:save", "text": "Save" }));
    asked
}

/// What a plugin asks of Studio's window for assets on Roblox, with the text that says so in the `output`,
/// or else why there is nothing to ask.
pub fn asset(job: &Value, on: &str) -> Result<(Value, String), String> {
    let of = |key: &str| job[key].as_str().unwrap_or_default();
    let (kind, test) = (of("kind"), job["test"] == true);
    let (asked, answers) = match of("flow") {
        "Pick" => (pick(kind, test), "it, or Cancel"),
        // Avatar items need Roblox's checks and a fee first.
        "Upload" if ["Model", "Animation", "Plugin"].contains(&kind) => {
            (save(kind, of("name"), test), "Save or Cancel")
        }
        _ => {
            let kind = if kind.is_empty() { "something" } else { kind };
            return Err(format!(
                "a plugin wants to put {kind} on Roblox that Headless Studio cannot upload yet; nothing was saved"
            ));
        }
    };
    let text = asked["text"].as_str().unwrap();
    let line = format!("{text} (`press` {answers}{})", there(on));
    Ok((asked, line))
}

/// Where an answer has to go, if not to the edited place.
pub fn there(name: &str) -> String {
    match name {
        "edit" => String::new(),
        name => format!(" with `on` \"{name}\""),
    }
}

/// The request for Studio's window that puts on Roblox what a plugin wants to save, as `how` says.
pub fn submit(how: &Value) -> Value {
    let mut job = json!({ "op": "submit" });
    for (of, to) in [
        ("name", "name"),
        ("description", "description"),
        ("group", "group"),
        ("asset", "id"),
    ] {
        job[to] = how[of].clone();
    }
    job.as_object_mut().unwrap().retain(|_, v| !v.is_null());
    job
}

/// How the way to Roblox ended: the number of the asset, or why Roblox takes none, in its words. Some
/// come as JSON.
pub fn saved(answer: &Value) -> Result<&Value, String> {
    let Some(why) = answer["error"].as_str() else {
        return match answer["id"].as_u64() {
            Some(1..) => Ok(&answer["id"]),
            _ => Err("Roblox did not confirm an asset number".into()),
        };
    };
    let told: Value = serde_json::from_str(why).unwrap_or_default();
    let why = told["simpleErrorMessage"].as_str().unwrap_or(why);
    Err(format!("it was not saved to Roblox: {why}"))
}

#[test]
fn a_question_that_is_gone_takes_no_other_with_it() {
    let mut plugins = Plugins::default();
    for number in [5, 7] {
        let mut asked = question("Stop?", 3, &["Yes", "No"]).unwrap();
        (asked["running"], asked["box"]) = (true.into(), number.into());
        plugins.asked.push(asked);
    }
    plugins.gone(6);
    plugins.gone(7);
    assert_eq!(plugins.running().unwrap()["box"], 5);
    assert!(plugins.shown("")["question"].get("box").is_none());
}

#[test]
fn an_upload_needs_an_asset_number() {
    assert!(saved(&json!({})).is_err());
    assert!(saved(&json!({"id":0})).is_err());
    assert!(saved(&json!({"id":234})).is_ok());
}

/// The line that tells it.
pub fn saved_line(answer: &Value) -> Value {
    let (level, text) = match saved(answer) {
        Ok(id) => ("info", format!("saved to Roblox as asset {id}")),
        Err(why) => ("error", why),
    };
    json!({ "level": level, "from": "studio", "text": text })
}

pub const STILL_SAVING: &str =
    "timed out: it still goes to Roblox, and the output says how it ends";

fn items(of: &Value) -> Vec<&Value> {
    let of = of.as_array().into_iter().flatten();
    of.flat_map(|i| [vec![i], items(&i["items"])].concat())
        .collect()
}

/// The one of these, each with its name in the engine, that has this id or else this text.
fn one<'a>(
    name: &str,
    of: impl Iterator<Item = (&'a str, &'a Value)>,
) -> Result<Option<(String, &'a Value)>, String> {
    let is = |v: &Value| v["id"] == name || v["text"] == name || v["title"] == name;
    let mut all: Vec<_> = of.filter(|(_, v)| is(v)).collect();
    if let Some(one) = all.iter().position(|(_, v)| v["id"] == name) {
        all = vec![all[one]];
    }
    if all.len() > 1 {
        let ids: Vec<_> = all.iter().map(|(_, v)| v["id"].to_string()).collect();
        return Err(format!("more than one is {name:?}: {}", ids.join(", ")));
    }
    Ok(all.pop().map(|(name, v)| (name.to_owned(), v)))
}

fn file_access(d: &Value) -> Option<Dialog> {
    let uri = &d["Uri"];
    if uri["PluginId"] != "VirtualFileSystem" || uri["ItemId"] != "PromptAccessPermission" {
        return None;
    }
    let input = &d["Input"];
    let plugin = input["pluginName"].as_str().unwrap_or("A plugin");
    let mode = if input["canWrite"] == true {
        "read and write"
    } else {
        "read"
    };
    let reason = input["reason"].as_str().unwrap_or_default();
    let revision = d["CustomRevision"].as_u64()?;
    let question = json!({
        "text": format!("{plugin} asks to {mode} local files: {reason}"),
        "answers": [
            {"id": format!("allow:{revision}"), "text": "Allow"},
            {"id": format!("deny:{revision}"), "text": "Deny"}
        ]
    });
    let response = |allow| json!({"custom": revision, "dmId": d["DataModelId"], "uri": uri, "selected": allow});
    Some((question, vec![response(true), response(false)]))
}

/// One of the dialogs that Studio builds of a title, a text and up to three buttons.
fn dialog(d: &Value) -> Option<Dialog> {
    let props = &d["Properties"];
    let said = ["Title", "Description"].map(|of| props[of].as_str().unwrap_or_default());
    let said = said.into_iter().filter(|text| !text.is_empty());
    let (mut answers, mut responses) = (Vec::new(), Vec::new());
    for name in ["PrimaryButton", "SecondaryButton", "TertiaryButton"] {
        let button = &props[name];
        if button["Uri"].is_object() && button["Disabled"] != true {
            answers.push(json!({"id": format!("dialog:{name}"), "text": button["Text"]}));
            responses.push(json!({"dmId": d["DataModelId"], "uri": d["Uri"], "button": name}));
        }
    }
    let question = json!({"text": said.collect::<Vec<_>>().join(": "), "answers": answers});
    (!responses.is_empty()).then_some((question, responses))
}

impl Plugins {
    /// The dialogs Studio shows now. Gives those that only tell something, each with its text and the
    /// one answer it takes: Studio's work stands still behind it until then.
    pub fn dialogs(&mut self, state: &str) -> Vec<(String, String)> {
        let state: Value = serde_json::from_str(state).unwrap_or_default();
        let of = |kind: &str| state[kind].as_array().into_iter().flatten();
        let (told, asked): (Vec<_>, Vec<_>) = of("VisibleDialogs")
            .filter_map(dialog)
            .partition(|(_, responses)| responses.len() == 1);
        self.access = of("VisibleCustomDialogs")
            .find_map(file_access)
            .or_else(|| asked.into_iter().next());
        let before = std::mem::take(&mut self.answered);
        self.answered = told.iter().map(|(_, r)| r[0].clone()).collect();
        told.into_iter()
            .filter(|(_, r)| !before.contains(&r[0]))
            .map(|(q, r)| {
                (
                    q["text"].as_str().unwrap_or_default().into(),
                    r[0].to_string(),
                )
            })
            .collect()
    }

    /// What the plugins of the test had and asked is gone.
    pub fn end_test(&mut self) {
        self.panels.retain(|id, _| id.starts_with("edit_"));
        let of_test = |a: &Value| items(&a["answers"]).iter().any(|a| a["id"] == "asset:test");
        self.asked.retain(|a| !of_test(a));
    }

    /// Studio's question about a plugin that works long, which runs on until the answer.
    pub fn running(&self) -> Option<&Value> {
        self.asked.last().filter(|a| a["running"] == true)
    }

    /// That plugin came to its end first: the box of this number.
    pub fn gone(&mut self, number: u64) {
        self.asked.retain(|a| a["box"] != number);
    }

    fn question(&self) -> Option<&Value> {
        self.asked
            .last()
            .or_else(|| self.access.as_ref().map(|a| &a.0))
    }

    pub fn pending(&self) -> usize {
        self.asked.len() + usize::from(self.access.is_some())
    }

    /// The panels of the DataModel `side`, which their ids name, or all.
    fn panels(&self, side: &str) -> impl Iterator<Item = (&String, &Value)> {
        let of = match side {
            "PlayClient" => "play_",
            "PlayServer" => "pserv_",
            "" => "",
            _ => "edit_",
        };
        self.panels.iter().filter(move |(id, _)| id.starts_with(of))
    }

    /// The buttons of the DataModel `side`, or all, with their names in the engine.
    fn buttons(&self, side: &str) -> impl Iterator<Item = (&String, &Value)> {
        let of = self.buttons.iter();
        let of = of.filter(move |(_, (of, _))| of == side || side.is_empty());
        of.map(|(name, (_, button))| (name, button))
    }

    /// The open panels, the menu and the question.
    pub fn shown(&self, side: &str) -> Value {
        let open = self.panels(side).filter(|p| p.1["open"] == true);
        let panels: Vec<_> = open.map(|p| p.1).collect();
        let mut shown = json!({ "panels": panels });
        if self.menu.is_array() {
            shown["menu"] = self.menu.clone();
        }
        if let Some(asked) = self.question() {
            let mut asked = asked.clone();
            asked.as_object_mut().unwrap().remove("box");
            shown["question"] = asked;
        }
        shown
    }

    /// All there is.
    pub fn listed(&self, side: &str) -> Value {
        let mut all = self.shown(side);
        all["plugins"] = self.list.clone().into();
        all["panels"] = self.panels(side).map(|p| p.1.clone()).collect();
        all["buttons"] = self.buttons(side).map(|b| b.1.clone()).collect();
        all
    }

    /// What has this id or else this text, with its name in the engine: an answer, or else an item of the
    /// menu, or else a button, or else a panel, which many plugins call the same.
    fn named(&self, name: &str, side: &str) -> Result<(String, &Value), String> {
        let answers = self.question().map(|a| items(&a["answers"]));
        for of in [answers.unwrap_or_default(), items(&self.menu)] {
            let of = of.into_iter().map(|i| (i["id"].as_str().unwrap(), i));
            if let Some(one) = one(name, of)? {
                return Ok(one);
            }
        }
        let button = one(name, self.buttons(side).map(|(name, b)| (&**name, b)))?;
        match button {
            Some(button) => Ok(button),
            None => one(name, self.panels(side).map(|(id, p)| (&**id, p)))?
                .ok_or_else(|| format!("no plugin shows {name:?}; `plugins` lists what is there")),
        }
    }

    /// The id of the open panel with this id or title.
    pub fn panel(&self, name: &str, side: &str) -> Result<String, String> {
        match one(name, self.panels(side).map(|(id, p)| (&**id, p)))? {
            Some((id, panel)) if panel["open"] == true => Ok(id),
            _ => Err(format!("{name:?} is no open panel")),
        }
    }

    pub fn press(&self, name: &str, side: &str) -> Result<Press, String> {
        let asked = self
            .asked
            .last()
            .and_then(|a| a["answers"][0]["id"].as_str());
        if asked.is_some_and(|id| id.starts_with("asset:") && id != "asset:save")
            && let Ok(asset) = name.parse()
        {
            return Ok(Press::Asset(asset));
        }
        let (id, one) = self.named(name, side)?;
        if let Some((q, responses)) = &self.access {
            // Only the actual answer can grant access, even if a plugin names a button Allow.
            let mut answers = q["answers"].as_array().into_iter().flatten();
            if let Some(at) = answers.position(|answer| std::ptr::eq(one, answer)) {
                return Ok(Press::Access(responses[at].to_string()));
            }
        }
        if one["enabled"] == false {
            return Err(format!("{name:?} is disabled right now"));
        }
        let number = |of: &str| of.parse().ok();
        let known = match id.split_once(':') {
            Some(("answer", at)) => number(at).map(|at| Press::Answer(at as u32)),
            Some(("asset", "save")) => Some(Press::Save),
            Some(("asset", _)) => Some(Press::Asset(0)),
            Some(("menu", at)) => (at.split_once(':'))
                .and_then(|(menu, at)| Some(Press::Item(number(menu)?, number(at)? as u32))),
            _ => one["open"]
                .as_bool()
                .map(|open| Press::Panel(id.clone(), !open)),
        };
        Ok(known.unwrap_or(Press::Button(id)))
    }
}
