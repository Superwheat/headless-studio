//! `rodium [--bundle DIR]`: a place in the Studio engine with nothing drawn, driven by one
//! JSON-RPC 2.0 request per line on stdin, answered per line on stdout. The tool names are
//! methods of their own for scripts; `initialize`, `tools/list` and `tools/call` make the same
//! stream an MCP server for agents. `--listen FILE` takes the same over a port, from programs that
//! come and go. `--sign-in` signs the user in to Studio from a terminal, and `--add-account` another
//! account beside that one. See docs/HEADLESS.md.
#![cfg(any(windows, target_os = "macos"))]
#[cfg_attr(target_os = "macos", path = "mac_accounts.rs")]
mod accounts;
mod adapter;
#[cfg(windows)]
mod adrift;
mod broken;
#[cfg_attr(target_os = "macos", path = "mac.rs")]
mod engine;
mod generation;
#[cfg_attr(target_os = "macos", path = "mac_studio.rs")]
mod installed;
#[cfg(target_os = "macos")]
mod mac_way;
mod output;
#[cfg(windows)]
mod page;
mod rejoin;
#[cfg(windows)]
mod room;
mod secrets;
pub mod studio;
mod trial;

use engine::Engine;
use renium_headless::listen::{self, Failure, Told, reply};
use renium_headless::whole;
use renium_ipc::PlayMode;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::env::temp_dir;
use std::io::{BufRead, ErrorKind, Write};
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PLAIN: &str = include_str!("plain.luau");

/// What a request to a test gets whose player went to another place of the experience.
const LEFT: &str = "the player went to another place before this was done";

/// Releases 1–5 keep their original names. New builds use the last six digits
/// for minor and patch so older updaters can compare them as integers.
fn release_name(build: u32) -> String {
    if build == 0 {
        return "source".into();
    }
    if build < 1_000_000 {
        return build.to_string();
    }
    let (major, minor, patch) = (build / 1_000_000, build / 1_000 % 1_000, build % 1_000);
    format!("{major}.{minor}.{patch}")
}

#[test]
fn release_names_match_the_numbers_in_old_and_new_updates() {
    assert_eq!(release_name(5), "5");
    assert_eq!(release_name(5_001_000), "5.1.0");
    assert_eq!(release_name(5_010_012), "5.10.12");
}

/// Keep the running build even if the updater replaces the program on disk.
#[derive(Clone, Default)]
struct Release {
    running: u32,
    #[cfg(target_os = "macos")]
    root: Option<PathBuf>,
    announced: u32,
    warned: u32,
}

impl Release {
    fn status(&self) -> Result<Value, String> {
        let mut now = engine::status()?;
        now["headless"] = release_name(self.running).into();
        if self.running != 0
            && let Some(n) = self.newer()
        {
            now["headless_update"] = release_name(n).into();
        }
        Ok(now)
    }

    /// Polling status must not use up the notice. Remind once on a failure,
    /// when a fix in the installed version might matter.
    fn notice(&mut self, name: &str, failed: bool) -> Option<String> {
        if self.running == 0 || name == "status" {
            return None;
        }
        let n = self.newer()?;
        if self.announced == n && (!failed || self.warned == n) {
            return None;
        }
        self.announced = n;
        if failed {
            self.warned = n;
        }
        Some(format!(
            "Rodium {} is installed. This session still runs {}. Restart Rodium after saving your work to use the update.",
            release_name(n),
            release_name(self.running)
        ))
    }
}

/// Keep the largest process for Windows' per-process limit. A large server
/// test can exhaust the computer even when each process fits by itself.
fn memory_use<'a>(processes: impl Iterator<Item = (u64, &'a str)>) -> Option<(u64, u64, String)> {
    let (mut count, mut total) = (0, 0);
    let (largest, name) = processes
        .inspect(|(n, _)| {
            count += 1;
            total += n;
        })
        .max()?;
    if count > usize::from(renium_ipc::PLAYERS_PER_CALL) + 2 {
        return Some((largest, total, "the whole test".into()));
    }
    let who = match name {
        "edit" => "the engine".into(),
        name => format!("the test's {name}"),
    };
    Some((largest, largest, who))
}

/// Available memory already excludes the server and players that are running.
/// Allow half as much again as Edit, with a floor for the cost outside the place.
fn server_room(
    clients: u8,
    running: usize,
    place: u64,
    free: u64,
    floor_mib: u64,
) -> Result<(), String> {
    let starts = (usize::from(clients) + 1).saturating_sub(running);
    let needed = starts as u64 * (place + place / 2).max(floor_mib << 20);
    if clients > renium_ipc::PLAYERS_PER_CALL && needed > free {
        let gb = |n: u64| n as f64 / renium_headless::GB as f64;
        return Err(format!(
            "too little memory for a server with {clients} clients in this place. \
             About {:.1} GiB more needed, {:.1} GiB available. Try fewer clients",
            gb(needed),
            gb(free)
        ));
    }
    Ok(())
}

#[test]
fn room_for_a_server_depends_on_the_place_and_the_whole_group() {
    use renium_headless::GB;
    assert!(server_room(50, 0, 180 << 20, 28 * GB, 384).is_ok());
    assert!(server_room(50, 0, 450 << 20, 28 * GB, 384).is_err());
    assert!(server_room(50, 9, 180 << 20, 20 * GB, 832).is_err());
    assert!(server_room(50, 50, 180 << 20, GB, 832).is_ok());
}

impl Engine {
    fn upload_grants(&mut self, timeout: Duration) -> Result<Vec<Value>, String> {
        let mut access = self.studio_tool(json!({"name":"upload_access","args":{}}), timeout)?;
        match access["grants"].take() {
            Value::Array(grants) => Ok(grants),
            _ => Err("upload permissions unavailable".into()),
        }
    }

    /// Studio starts the first group with the server. Ask that server for the rest
    /// once, outside the readiness probes which can be retried.
    fn add_players(&mut self, clients: u8, end: Instant) -> Result<(), String> {
        let batch = renium_ipc::PLAYERS_PER_CALL;
        let groups = (clients - 1) / batch;
        let code = format!(
            "local test = game:GetService('StudioTestService') \
             while not game:GetService('RunService'):IsRunning() do task.wait() end \
             for i = 1, {groups} do test:AddPlayers({batch}) end"
        );
        self.run(
            &code,
            Some("server"),
            end.saturating_duration_since(Instant::now()),
        )?;
        Ok(())
    }
}

/// A failed save must reach the caller, but only after closing the editor and waiting out the old version.
fn finish_team(next: Option<Instant>, saved: Result<(), String>) -> Result<(), String> {
    if let Some(next) = next {
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
    saved.map_err(|e| {
        format!("Last Team Create save unconfirmed ({e}). Reopening now may lose changes.")
    })
}

/// Somebody who is signed in to Studio here.
#[derive(Clone, serde::Serialize)]
pub struct Account {
    id: u64,
    name: String,
    /// Studio works as this one when it is not told of any.
    default: bool,
}

/// The one that `--add-account` signs in.
static NEW: Account = Account {
    id: 0,
    name: String::new(),
    default: false,
};

impl Account {
    /// How to sign in again when Roblox takes the saved sign-in no longer.
    fn sign_in(account: Option<&Self>) -> String {
        format!("{} {}", installed::command(), Self::option(account))
    }

    fn option(account: Option<&Self>) -> String {
        match account.filter(|a| !a.default) {
            Some(a) if a.name.is_empty() => "--add-account".into(),
            Some(a) => format!("--sign-in --account {}", a.name),
            None => "--sign-in".into(),
        }
    }
}

struct Trial<'a> {
    saved: &'a Path,
    play: bool,
}

struct Session {
    release: Release,
    /// The engine that was named; none for that of the installed Renium Studio.
    bundle: Option<PathBuf>,
    size: (u32, u32),
    trace: Option<PathBuf>,
    /// The plugins the engine loads, and whether it loads the user's too.
    plugins: Vec<PathBuf>,
    #[cfg(target_os = "macos")]
    native_helper: Option<engine::NativeHelper>,
    own_plugins: bool,
    sign_in: bool,
    /// Whoever signs in does so on this computer, where it has a screen.
    #[cfg(windows)]
    here: bool,
    /// Whom `--account` names, and who the engine works as.
    account: Option<String>,
    works_as: Option<Account>,
    /// The folder for changes that were not saved.
    left: PathBuf,
    /// Such a copy of the place that `open` is to open.
    changes: Option<PathBuf>,
    engine: Option<Engine>,
    /// A place that waits for Roblox to open again.
    #[cfg(windows)]
    adrift: Option<adrift::Adrift>,
    #[cfg(target_os = "macos")]
    expired_open: Option<Box<Engine>>,
    /// The capture that the request at hand began: its number in the engine, and its path.
    begun: Option<(u64, String)>,
    /// `close` was asked for.
    closed: bool,
    /// An agent works here, over MCP. Its program can end at any moment, also in the middle of its work.
    agent: bool,
    studio: studio::Studio,
    /// How long the renderer stays after a capture.
    linger: u32,
}

// A template opens as an unpublished copy. Its source is never a default save destination.
fn opened(place: Value, actual: u64) -> Result<Value, String> {
    if let Some(id) = place["placeId"].as_u64()
        && place["version"].is_null()
        && actual != id
    {
        return match actual {
            0 => Ok(json!({"templateId":id})),
            _ => Err(format!("Studio opened place {actual} instead of {id}")),
        };
    }
    Ok(place)
}

/// Check both the requested name and its destination before Studio imports a file.
fn upload_path(path: &str, grants: &[Value]) -> Result<String, String> {
    if !Path::new(path).is_absolute() && !path.starts_with('/')
        || path.split(['/', '\\']).any(|s| matches!(s, "." | ".."))
    {
        return Err("give an absolute file path without . or .. segments".into());
    }
    let path = PathBuf::from(whole(path)?);
    for grant in grants {
        let Some(root) = grant["path"].as_str().map(Path::new) else {
            continue;
        };
        let within = |file: &Path, root: &Path| {
            if grant["folder"] == true {
                file.starts_with(root)
            } else {
                file == root
            }
        };
        if within(&path, root)
            && let Ok(real) = path.canonicalize()
            && let Ok(root) = root.canonicalize()
            && within(&real, &root)
            && real.is_file()
        {
            return Ok(renium_headless::plain(
                real.to_str().ok_or("invalid file name")?,
            ));
        }
    }
    Err("select a file in a folder approved for uploads in Studio's MCP Permissions".into())
}

#[test]
fn upload_grants_apply_to_files_and_their_destinations() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("assets");
    std::fs::create_dir(&folder).unwrap();
    let image = folder.join("image.png");
    let other = root.path().join("assets.png");
    std::fs::write(&image, []).unwrap();
    std::fs::write(&other, []).unwrap();
    let grants = [json!({"path":folder,"folder":true})];
    let allowed = |path: &Path| upload_path(path.to_str().unwrap(), &grants).is_ok();
    assert!(allowed(&image));
    assert!(!allowed(&other));
    #[cfg(target_os = "macos")]
    {
        let link = folder.join("link.png");
        std::os::unix::fs::symlink(other, &link).unwrap();
        assert!(!allowed(&link));
    }
}

fn tools() -> Value {
    let tool = |name: &str, description: &str, properties: Value, required: &[&str]| {
        json!({
            "name": name,
            "description": description,
            "inputSchema": { "type": "object", "properties": properties, "required": required },
        })
    };
    let account = json!({
        "type": ["string", "integer"],
        "description": "Who to work as, by user name or number, when several accounts are signed in here (see accounts).",
    });
    let on = json!({
        "type": "string",
        "description": "edit, server or client; client1, client2, … in a test with several clients. Default: the client in a test, else edit.",
    });
    let seconds = |description: &str| json!({ "type": "number", "minimum": 0, "maximum": 86400, "description": description });
    let timeout = seconds("Seconds, default 60.");
    let loading = seconds(
        "Seconds to wait for content. By default the viewport allows 60 seconds without a change in the queue, up to 180 seconds in all.",
    );
    let files = json!({ "type": "array", "items": { "type": "string" }, "description": "The answer when a plugin asks for a file meanwhile." });
    let panel = json!({ "type": "string", "description": "Id or title of a plugin's open panel, instead of the viewport." });
    let start = seconds("Seconds, default 180.");
    let side = json!({ "type": "integer", "minimum": 1, "maximum": 16384 });
    let linger = json!({ "type": "number", "minimum": 0, "maximum": u32::MAX as f64 / 1000.0, "description": "Seconds the renderer stays afterwards, default 10." });
    let mut list = json!([
        tool(
            "open_cloud_invoke",
            "Call Open Cloud under the open experience's MCP permissions. Pass a path under https://apis.roblox.com with its query string, the required scopes and an optional JSON body. Never supply credentials. Writes affect live data.",
            json!({ "method": { "type": "string", "enum": ["GET","POST","PUT","PATCH","DELETE"] },
                "endpoint": { "type": "string" },
                "scopes": { "type": "array", "items": { "type": "string" } },
                "body": { "type": "string", "description": "JSON, or an object of form fields for multipart." },
                "bodyEncoding": { "type": "string", "enum": ["json","multipart"] },
                "files": { "type": "array", "maxItems": 5, "description": "Local assets under folders approved in Studio. Implies multipart.",
                    "items": { "type": "object", "required": ["name","path"], "properties": {
                        "name": { "type": "string" }, "path": { "type": "string" }, "contentType": { "type": "string" }
                    } }
                } }),
            &["method", "endpoint"]
        ),
        tool(
            "list_place",
            "List recent Roblox places, local files, experiences you own, a group's, shared ones, groups you can create in, templates or all places of a universe. Pass a result's place_id or file_path to open_place.",
            json!({
                "source": { "type": "string", "enum": ["recent", "local", "mine", "group", "shared", "groups", "templates", "universe_places"] },
                "query": { "type": "string", "description": "Filter names by this text." },
                "page_index": { "type": "integer", "minimum": 0, "description": "Zero-based, default 0." },
                "page_size": { "type": "integer", "minimum": 1, "maximum": 100, "description": "Default 25." },
                "group_id": { "type": "integer", "minimum": 1, "description": "Required for group." },
                "universe_id": { "type": "integer", "minimum": 1, "description": "Required for universe_places." },
                "account": account
            }),
            &["source"]
        ),
        tool(
            "open_place",
            "Open a Roblox place by place_id or a local .rbxl or .rbxlx by file_path. An optional universe_id is checked against Roblox.",
            json!({ "file_path": { "type": "string" }, "place_id": { "type": "integer", "minimum": 1 },
                "universe_id": { "type": "integer", "minimum": 1 }, "account": account }),
            &[]
        ),
        tool(
            "close_place",
            "Close this place. Save first or explicitly discard unsaved changes. Team Create keeps changes.",
            json!({ "discard_unsaved_changes": { "type": "boolean" } }),
            &[]
        ),
        tool(
            "open",
            "Open a .rbxl or .rbxlx file, or a published place by placeId. Studio looks up a missing universeId.",
            json!({ "path": { "type": "string" }, "placeId": { "type": "integer", "minimum": 1 }, "universeId": { "type": "integer", "minimum": 1 },
                "changes": { "type": "string", "description": "A copy that a session of the place at path left with its unsaved changes. The place opens with them, and its file stays as it is until a save." },
                "version": { "type": "integer", "minimum": 1, "description": "An older version of the published place, as a copy that is not on Roblox." },
                "account": account, "timeout": start }),
            &[]
        ),
        tool(
            "run",
            "Run Luau as Studio's command bar does. Returns the returned values and the output.",
            json!({ "code": { "type": "string" }, "on": on, "files": files, "timeout": timeout }),
            &["code"]
        ),
        tool(
            "play",
            "Start a test: solo (one player), run (no player) or server (with clients in processes of their own).",
            json!({ "mode": { "type": "string", "enum": ["solo", "run", "server"] },
                "clients": { "type": "integer", "minimum": 1, "maximum": renium_ipc::MAX_TEST_CLIENTS },
                "timeout": seconds("Seconds for the whole start. By default, 180 seconds per stage on Windows and Wine, 180 seconds total on macOS.") }),
            &[]
        ),
        tool(
            "stop",
            "Stop the test and return to Edit.",
            json!({ "timeout": timeout, "keepScripts": { "type": "boolean", "description": "Answer Yes when Studio asks whether to keep script edits made during Play. Default false." } }),
            &[]
        ),
        tool(
            "wait",
            "Let the engine run for some seconds, or until a Luau expression is true.",
            json!({ "seconds": seconds("Default 1."), "until": { "type": "string" }, "on": on, "timeout": timeout }),
            &[]
        ),
        tool(
            "capture",
            "Draw the viewport and save it as PNG; several frames make a recording.",
            json!({ "path": { "type": "string", "description": "Default: a new file in the temporary folder." },
                "width": side, "height": side,
                "frames": { "type": "integer", "minimum": 1, "maximum": u32::MAX, "description": "Default 1." },
                "fps": { "type": "number", "minimum": 0.01, "maximum": 1000, "description": "Of a recording, default 30." },
                "sound": { "type": "boolean", "description": "Also a WAV of what played during a recording." },
                "panel": panel, "on": on,
                "linger": linger,
                "timeout": loading }),
            &[]
        ),
        tool(
            "draw",
            "Draw every frame as for a person, without a picture, until `seconds` after everything on view is loaded.",
            json!({ "seconds": seconds("Default 0."),
                "width": side, "height": side,
                "on": on,
                "linger": linger,
                "timeout": loading }),
            &[]
        ),
        tool(
            "adapter",
            "The graphics adapter the engine draws with, and whether that is a graphics card or the processor.",
            json!({ "timeout": timeout }),
            &[]
        ),
        tool(
            "input",
            "Keys, mouse and touch for the test or for a plugin's panel, one after another. Positions are pixels of the viewport or the panel.",
            json!({ "events": { "type": "array", "items": { "type": "object", "properties": {
                    "key": { "type": "string", "description": "Name of an Enum.KeyCode, e.g. W, Space, Return. With `at` a stick of the gamepad ([x, y]) or a trigger ([0 to 1]) stays there." },
                    "mouse": { "type": "string", "enum": ["left", "right", "middle"] },
                    "touch": { "type": "integer", "description": "Number of the finger." },
                    "state": { "type": "string", "enum": ["down", "move", "up"], "description": "Of a key, button or finger; without it, down and up. The mouse needs no button to move." },
                    "wheel": { "type": "integer", "description": "Notches, up is positive." },
                    "text": { "type": "string", "description": "Typed into the focused TextBox." },
                    "at": { "type": ["array", "string"], "items": { "type": "number" }, "description": "Where a mouse or touch event is: x, y, or the text of what is there, or its name, as `look` tells it. Default: where the mouse is." },
                    "instance_path": { "type": "string", "description": "Instead of at, a dot path to an on-screen object. Resolved when the event runs." },
                    "by": { "type": "array", "items": { "type": "number" }, "description": "Instead of `at`: how far the mouse moves. While the game holds it still, as in first person or with the right button down, this turns the camera, and so does the way from one `at` to the next." },
                    "controller": { "type": "string", "enum": ["Generic", "PS4", "PS5", "XboxOne", "Quest2", "Quest3", "GenericHandheld", "TVRemote", "none"], "description": "Connect Studio's simulated controller of this kind; the buttons and sticks after it are its own. Quest2 and Quest3 are headsets, which turn VR on. It stays until `none` or the end of the test." },
                    "part": { "type": "string", "enum": ["Head", "LeftHand", "RightHand"], "description": "Of a simulated headset: move it `at` [x, y, z] in studs and `turn` it to [x, y, z] in degrees, as VRService:GetUserCFrame tells it." },
                    "turn": { "type": "array", "items": { "type": "number" } },
                    "wait": { "type": "number", "description": "Seconds until the next event." } } } },
                "panel": panel, "on": on, "files": files, "timeout": timeout }),
            &["events"]
        ),
        tool(
            "plugins",
            "The plugins, their buttons and actions, their panels, the menu that waits for a choice, and what Studio asks, such as whether a plugin may use a website.",
            json!({ "on": on, "timeout": timeout }),
            &[]
        ),
        tool(
            "managePlugin",
            "Check or change one store plugin in Edit. Changes apply to the signed-in user's Studios. Install requires a plugin the user already owns.",
            json!({ "action": { "type": "string", "enum": ["status", "install", "uninstall", "enable", "disable", "update", "autoUpdate", "manualUpdate"] },
                "asset": { "type": "integer", "minimum": 1, "maximum": 9_007_199_254_740_991_u64, "description": "Roblox plugin asset number." },
                "timeout": timeout }),
            &["action", "asset"]
        ),
        tool(
            "complete",
            "Ask Studio and its plugins for completions at the caret in Edit. Open a script with ScriptEditorService:OpenScriptDocumentAsync. An item's textEdit gives newText and the one-based insert and replace ranges for ScriptDocument:EditTextAsync.",
            json!({ "timeout": timeout }),
            &[]
        ),
        tool(
            "look",
            "What a plugin's panel shows, or without one the 3D view: the plugins' interfaces over it, and in a test the player's screen. Each text, button and text box in view with the place of its middle and its size, for `at` of `input`.",
            json!({ "panel": panel, "on": on, "timeout": timeout }),
            &[]
        ),
        tool(
            "press",
            "Press the button of a plugin, choose an item of its menu, close or open its panel, or answer what Studio asks about it. Returns the panels, the menu and the question there are then.",
            json!({ "id": { "type": "string", "description": "As `plugins` lists it, or its text if only one has it." },
                "saveAs": { "type": "object", "description": "For Save, which puts on Roblox what a plugin wants to save there: what is to be unlike the name it has, no description, the place's owner and a new asset. An asset that is overwritten keeps its own.",
                    "properties": { "name": { "type": "string" }, "description": { "type": "string" },
                        "group": { "type": "integer", "description": "The number of a group, or 0 for you." },
                        "asset": { "type": "integer", "description": "The number of an asset to overwrite." } } },
                "on": on, "files": files, "timeout": timeout }),
            &["id"]
        ),
        tool(
            "save_place",
            "Save the open Roblox place without publishing, or write a local place to its file. Only include notes if asked to label this version. Even with no edits a title can replace notes on the latest version. Check notesSaved separately from status.",
            json!({ "notes": { "type": "string", "description": "Optional version history title. Studio shortens long titles. Local files have no version history." } }),
            &[]
        ),
        tool(
            "save",
            "Save the open place to its file, or to `path`, which is its file from then on. With Team Create `path` gets a copy.",
            json!({ "path": { "type": "string" }, "timeout": timeout }),
            &[]
        ),
        tool(
            "publish",
            "Send the open place to Roblox as a new version, which players get from then on.",
            json!({ "live": { "type": "boolean", "description": "false only saves the version there, and players keep the one they have. Default true." },
                "placeId": { "type": "integer", "minimum": 1, "description": "The place to replace, with its universeId. Default: the one that was opened." },
                "universeId": { "type": "integer", "minimum": 1 }, "timeout": seconds("Seconds, default 600.") }),
            &[]
        ),
        tool(
            "teamCreate",
            "Turn Team Create on or off for the open place, which then opens again from Roblox. With it on, others edit it at the same time and every change is on Roblox at once.",
            json!({ "on": { "type": "boolean" }, "timeout": start }),
            &["on"]
        ),
        tool(
            "secrets",
            "The local secrets of the open place's experience, which HttpService:GetSecret finds in a test, as in Studio's Experience Settings. Lists their names and domains, never a value, after making the changes asked for.",
            json!({ "set": { "type": "array", "description": "Secrets to add or change.",
                    "items": { "type": "object", "required": ["name"], "properties": {
                        "name": { "type": "string" },
                        "value": { "type": "string", "description": "Needed for a new one." },
                        "domain": { "type": "string", "description": "Where it may be sent, such as api.example.com, *.example.com or * for anywhere. Needed for a new one." } } } },
                "remove": { "type": "array", "items": { "type": "string" }, "description": "Names." },
                "timeout": timeout }),
            &[]
        ),
        tool(
            "finish",
            "End a capture or draw that runs, with one more frame; its own answer then says how many there are.",
            json!({ "on": { "type": "string", "description": "What the capture was asked for with. Default: every capture." },
                "of": { "type": "string", "enum": ["capture", "draw"], "description": "Default: both." } }),
            &[]
        ),
        tool(
            "prepare",
            "Read what a test needs now and release it after 10 s if none starts. With testCopy instead, let the caller change the next test's copy before it opens.",
            json!({ "mode": { "type": "string", "enum": ["solo", "run", "server"], "description": "Default solo. With testCopy, specify solo for ordinary Play (check soloTestCopy in the reply), or omit mode for a separate server." },
                "clients": { "type": "integer", "minimum": 1, "maximum": renium_ipc::MAX_TEST_CLIENTS, "description": "Total players in a server test started by a plugin." },
                "testCopy": { "type": "string", "description": "An empty absolute directory. Rename place.rbxl to taken.rbxl within 5 seconds and the changed file to ready.rbxl within 120 seconds." } }),
            &[]
        ),
        tool(
            "accounts",
            "The Roblox accounts that are signed in here. Pass a name as account to open, open_place or list_place to work as that one. Without it the default is used. Each session of this program can work as another at the same time.",
            json!({}),
            &[]
        ),
        tool(
            "status",
            "Rodium version and any installed update, the account, test state, memory and CPU time of the engine's processes, and new output.",
            json!({}),
            &[]
        ),
        tool(
            "close",
            "Close the place without saving and end the engine.",
            json!({}),
            &[]
        ),
    ]);
    generation::extend(list.as_array_mut().unwrap(), tool);
    studio::extend(list.as_array_mut().unwrap(), tool);
    list
}

impl Session {
    fn engine(&mut self) -> Result<&mut Engine, String> {
        self.engine.as_mut().ok_or_else(engine::none)
    }

    #[cfg(target_os = "macos")]
    fn home(&self) -> Result<PathBuf, String> {
        let bundle = self.bundle.clone();
        Ok(bundle
            .map_or_else(|| installed::location(false), Ok)?
            .join("home"))
    }

    /// Everybody who is signed in to Studio here, the default first.
    fn accounts(&mut self) -> Result<Vec<Account>, String> {
        // Only an open place tells on the Mac who the default is.
        #[cfg(target_os = "macos")]
        if self.engine.is_none() && accounts::unknown(&self.home()?) {
            let (signs_in, works_as) = (self.sign_in, self.works_as.take());
            self.sign_in = false;
            if let Ok(mut engine) = self.start(&Value::Null, Duration::from_secs(60), 0) {
                engine.shutdown()?;
            }
            (self.sign_in, self.works_as) = (signs_in, works_as);
        }
        self.known_accounts()
    }

    fn known_accounts(&self) -> Result<Vec<Account>, String> {
        #[cfg(windows)]
        let all = accounts::all();
        #[cfg(target_os = "macos")]
        let all = accounts::all(&self.home()?);
        let account = |(id, name, default)| Account { id, name, default };
        let mut all: Vec<_> = all.into_iter().map(account).collect();
        all.sort_by_key(|a| (!a.default, a.name.to_lowercase()));
        Ok(all)
    }

    /// The account that a request names, else that of `--account`, else the default.
    fn account(&mut self, named: &Value) -> Result<Option<Account>, String> {
        let named = match named {
            Value::Null => self.account.clone(),
            Value::String(name) => Some(name.clone()),
            number => Some(number.to_string()),
        };
        let Some(named) = named else {
            return Ok(self.known_accounts()?.into_iter().find(|a| a.default));
        };
        let all = self.accounts()?;
        let is = |a: &&Account| a.name.eq_ignore_ascii_case(&named) || a.id.to_string() == named;
        if let Some(found) = all.iter().find(is) {
            return Ok(Some(found.clone()));
        }
        let names: Vec<_> = all.into_iter().map(|a| a.name).collect();
        let others = match &names[..] {
            [] => "nobody is".into(),
            names => format!("only {}", names.join(", ")),
        };
        Err(format!(
            "{named} is not signed in to Studio here, {others}. Sign in with {} --add-account",
            installed::command()
        ))
    }

    fn validate(name: &str, a: &Value, request: &Value) -> Result<&'static Value, String> {
        if !a.is_null() && !a.is_object() {
            return Err(format!("{name} takes an object of named arguments"));
        }
        // A misplaced Save As path would overwrite the open file. These requests
        // can also discard edits or stop every recording when given no arguments.
        let strict = matches!(
            name,
            "save"
                | "publish"
                | "close"
                | "stop"
                | "finish"
                | "managePlugin"
                | "secrets"
                | "list_place"
                | "open_place"
                | "close_place"
                | "save_place"
                | "get_permissions"
                | "request_permission_change"
                | "create_skill"
                | "edit_skill"
                | "open_cloud_invoke"
        );
        if strict {
            let extra = |v: &Value, keys: &[&str]| {
                v.as_object()
                    .is_some_and(|o| o.keys().any(|k| !keys.contains(&k.as_str())))
            };
            let outer = ["jsonrpc", "id", "method", "params", "_meta"];
            if extra(request, &outer) {
                return Err(format!("put the arguments of {name} in params"));
            }
            if request["method"] == "tools/call"
                && extra(&request["params"], &["name", "arguments", "_meta"])
            {
                return Err(format!("put the arguments of {name} in params.arguments"));
            }
        }
        static TOOLS: std::sync::LazyLock<Value> = std::sync::LazyLock::new(tools);
        let takes = (TOOLS.as_array().unwrap().iter())
            .find(|t| t["name"] == name)
            .map_or(&Value::Null, |t| &t["inputSchema"]["properties"]);
        for (key, v) in a.as_object().into_iter().flatten() {
            let kind = &takes[key];
            if strict && kind.is_null() {
                return Err(format!("{name} takes no argument named {key}"));
            }
            let fits = match kind["type"].as_str() {
                Some("integer") => v.as_u64().is_some_and(|n| {
                    n >= kind["minimum"].as_u64().unwrap_or(0)
                        && n <= kind["maximum"].as_u64().unwrap_or(u64::MAX)
                }),
                Some("number") => v.as_f64().is_some_and(|n| {
                    kind["minimum"].as_f64().is_none_or(|min| n >= min)
                        && kind["maximum"].as_f64().is_none_or(|max| n <= max)
                }),
                Some("string") => {
                    v.is_string()
                        && kind["enum"]
                            .as_array()
                            .is_none_or(|options| options.contains(v))
                }
                Some("boolean") => v.is_boolean(),
                Some("array") => v.is_array(),
                _ => true,
            };
            if !fits && (strict || !v.is_null()) {
                if matches!(name, "secrets" | "open_cloud_invoke") {
                    return Err(format!("{key} takes {kind}"));
                }
                return Err(format!("{key} cannot be {v}, it takes {kind}"));
            }
        }
        Ok(takes)
    }

    /// Studio can be refused both at open and before the first sign-in.
    fn another(
        &self,
        engine: Engine,
        why: String,
        copy: installed::Studio,
        tried: &mut Vec<installed::Studio>,
    ) -> Result<(PathBuf, installed::Studio), String> {
        if let Some(because) = engine.unusable()
            && installed::may_change(&copy, self.bundle.is_some(), because)
        {
            drop(engine);
            eprintln!("{why}. Getting another Roblox Studio.");
            let bundle = installed::another(&copy, because).map_err(|e| format!("{why}: {e}"))?;
            tried.push(copy);
            let next = installed::copy(&bundle);
            if !tried.contains(&next) {
                return Ok((bundle, next));
            }
        }
        Err(why)
    }

    /// Opens a place, with another copy of Studio when this one can be used no longer.
    fn start(&mut self, place: &Value, timeout: Duration, from: u64) -> Result<Engine, String> {
        self.open_place(place, timeout, from, None)
            .inspect_err(|_| self.failed_open())
    }

    // Even when no Studio works, a newer Rodium may know how to use it.
    // A candidate's own --try calls open_place directly and must never start another trial.
    fn failed_open(&self) {
        if self.bundle.is_none() && renium_fetch::configured() {
            installed::keep_up(None);
        }
    }

    fn open_place(
        &mut self,
        place: &Value,
        timeout: Duration,
        from: u64,
        trial: Option<Trial<'_>>,
    ) -> Result<Engine, String> {
        let mut bundle = match &self.bundle {
            Some(bundle) => bundle.clone(),
            None => installed::bundle()?,
        };
        let mut tried = Vec::new();
        let mut copy = installed::copy(&bundle);
        let mut saved = None;
        let mut retry_until = None::<Instant>;
        #[cfg(windows)]
        let (mut stood, mut away, mut distrusts) = (false, false, None::<Instant>);
        let mut engine = loop {
            let place = saved.as_ref().unwrap_or(place);
            // Preparing a bundle is separate. The queue, launch and any retry
            // with this bundle all count against the same open timeout.
            let until = retry_until.unwrap_or_else(|| Instant::now() + timeout);
            // A start-page query opens a temporary editor. User plugins must
            // first run when the user actually opens a place.
            let mut engine = Engine::start(
                &copy,
                self.size,
                self.trace.as_deref(),
                if place.is_null() { &[] } else { &self.plugins },
                self.own_plugins && !place.is_null(),
                self.sign_in,
                self.works_as.as_ref(),
                self.left.clone(),
                place,
                #[cfg(windows)]
                Some(until),
                // Nobody cuts a sign-in short on the Mac: one that is being saved would be lost.
                (cfg!(windows) || !self.sign_in).then_some(from),
            )?;
            #[cfg(target_os = "macos")]
            if let Some(helper) = &self.native_helper {
                engine.native_helper(helper)?;
            }
            let left = || until.saturating_duration_since(Instant::now());
            let opened = engine.open(place.clone(), self.changes.as_deref(), left());
            engine.asker = None;
            // A new engine can open and run code, yet end at its first save.
            // Reopen in a fresh process with this same copy before marking it good.
            if saved.is_some() {
                opened?;
                // Solo exercises both sides in this same process. Stop must return a
                // working editor before an update can replace the previous Studio.
                if trial.as_ref().is_some_and(|t| t.play) {
                    let wait = left();
                    #[cfg(windows)]
                    let wait = Some(wait);
                    if engine.play(PlayMode::Solo, wait)? {
                        return Err("Studio ended the test before it started".into());
                    }
                    for side in ["server", "client"] {
                        engine.run(
                            "assert(game:GetService('RunService'):IsRunning())",
                            Some(side),
                            left(),
                        )?;
                    }
                    engine.stop_with_scripts(left(), false)?;
                }
                engine.run(
                    "assert(workspace:FindFirstChild('SavedByStudio'))",
                    Some("edit"),
                    left(),
                )?;
                break engine;
            }
            let Err(why) = opened else {
                if let Some(test) = &trial {
                    engine.run(
                        "Instance.new('Folder', workspace).Name = 'SavedByStudio'",
                        None,
                        left(),
                    )?;
                    // XML and binary places take different save paths.
                    engine.save(None, left())?;
                    let path = test.saved.to_string_lossy().into_owned();
                    engine.save(Some(path.clone()), left())?;
                    saved = Some(Value::String(path));
                    retry_until = Some(until);
                    continue;
                }
                break engine;
            };
            // One that can't begin without an answer ends sooner than it would be sure.
            #[cfg(windows)]
            {
                distrusts = engine.distrusts.map(|at| distrusts.unwrap_or(at));
                if distrusts.is_some_and(Engine::sure) {
                    return Err(engine.unreached());
                }
            }
            // Studio got no answer to its sign-in. Roblox may answer again before the time is over.
            #[cfg(windows)]
            let unanswered = {
                away |= engine.offline;
                engine.offline && engine.gone.is_some()
            };
            #[cfg(target_os = "macos")]
            let (why, unanswered) = if engine.distrusts() {
                // Studio 0.750 can report a certificate error while exiting for an
                // update. Only that exit permits trying a newer, signed Studio.
                if engine.unusable() != Some(installed::REFUSED) {
                    return Err(unreached(Some(renium_ipc::UNTRUSTED)));
                }
                (format!("{why} after rejecting a certificate"), false)
            } else {
                (why, engine.unanswered())
            };
            if unanswered && Instant::now() + AGAIN < until {
                retry_until = Some(until);
                drop(engine);
                std::thread::sleep(AGAIN);
                continue;
            }
            #[cfg(windows)]
            if unanswered && distrusts.is_some() || away && why == "timed out" {
                return Err(engine.unreached());
            }
            // The watchdog saw a stall before login. Drop the pipe normally and
            // give a fresh engine the time left on the same request, once.
            #[cfg(windows)]
            if engine.stuck {
                if std::mem::replace(&mut stood, true) {
                    return Err(why);
                }
                retry_until = Some(until);
                continue;
            }
            #[cfg(target_os = "macos")]
            if why == "timed out" || !self.sign_in && check_stop(Some(from), None).is_err() {
                self.expired_open = Some(Box::new(engine));
                return Err(why);
            }
            (bundle, copy) = self.another(engine, why, copy, &mut tried)?;
            #[cfg(windows)]
            {
                (retry_until, stood, away) = (None, false, false);
            }
        };
        installed::worked(&copy, self.bundle.is_some());
        #[cfg(windows)]
        let folder = &copy;
        #[cfg(target_os = "macos")]
        let folder = &copy.folder;
        if let Ok(reason) = std::fs::read_to_string(folder.join(".renium-update")) {
            engine.print(json!({"level":"warning", "from":"headless", "text":reason.trim()}));
        }
        if !tried.is_empty() {
            engine.print(json!({"level":"warning", "from":"headless",
                "text":"Studio could not open this place. It is open in another copy of Studio now."}));
        }
        match &mut self.bundle {
            Some(given) => *given = bundle,
            None if trial.as_ref().is_some_and(|t| t.play) => (),
            None => installed::keep_up(Some(&bundle)),
        }
        Ok(engine)
    }

    fn tool(&mut self, name: &str, a: &Value, asked: &Asked) -> Result<Told, String> {
        let takes = Self::validate(name, a, &asked.request)?;
        let seconds = |key: &str, default: f64| {
            Duration::from_secs_f64(a[key].as_f64().unwrap_or(default).clamp(0.0, 86_400.0))
        };
        // On a busy or slow computer the programs of a place or a test take minutes to start.
        let usual = match name {
            "open"
            | "play"
            | "list_place"
            | "open_place"
            | "get_permissions"
            | "request_permission_change"
            | "open_cloud_invoke"
            | "list_skills"
            | "skill"
            | "create_skill"
            | "edit_skill" => 180.0,
            // A big place takes minutes on a slow line, and Studio itself says when nothing moves.
            "publish" | "save_place" => 600.0,
            _ => 60.0,
        };
        let timeout = seconds("timeout", usual);
        let text = |key: &str| a[key].as_str().ok_or_else(|| format!("{key} is missing"));
        let on = a["on"].as_str();
        if name == "input" && asked.at.elapsed() >= timeout {
            return Err("timed out before Studio received the input".into());
        }
        #[cfg(windows)]
        if !matches!(name, "status" | "adapter" | "accounts" | "close") {
            self.rejoin(asked.at + timeout, asked.from)?;
        }
        #[cfg(target_os = "macos")]
        if on != Some("edit")
            && matches!(
                name,
                "run" | "wait" | "capture" | "draw" | "input" | "look" | "press" | "plugins"
            )
            && let Some(engine) = &mut self.engine
        {
            engine.await_client(on, timeout)?;
        }
        #[cfg(target_os = "macos")]
        if matches!(name, "run" | "input" | "press")
            && let Some(files) = a["files"].as_array().filter(|paths| !paths.is_empty())
        {
            self.engine()?.offer_files(files)?;
        }
        #[cfg(windows)]
        if let ("run" | "input" | "press", Some(engine)) = (name, &mut self.engine) {
            engine.files = match a["files"].as_array() {
                Some(files) => {
                    let files = files.iter().map(|f| whole(f.as_str().unwrap_or_default()));
                    Some(files.collect::<Result<Vec<_>, _>>()?.join("\n"))
                }
                None => None,
            };
        }
        if let ("input" | "play" | "stop", Some(engine)) = (name, &mut self.engine) {
            engine.leave_menu()?;
        }
        let about = match name {
            "list_place"
            | "get_permissions"
            | "request_permission_change"
            | "list_skills"
            | "skill"
            | "create_skill"
            | "edit_skill" => {
                let named = self.account(&a["account"])?;
                if name == "list_place" {
                    match text("source")? {
                        "group" if a["group_id"].is_null() => {
                            return Err("group_id is required".into());
                        }
                        "universe_places" if a["universe_id"].is_null() => {
                            return Err("universe_id is required".into());
                        }
                        _ => {}
                    }
                }
                let mut work = json!({"name":name, "args":a});
                if matches!(name, "get_permissions" | "request_permission_change") {
                    if name == "request_permission_change" {
                        studio::permissions::validate(a)?;
                    }
                    work["args"]["elicitation_supported"] = asked.form.is_some().into();
                    if let Some(engine) = &self.engine {
                        if a["experience_id"].is_null() && !engine.place["universeId"].is_u64() {
                            return Err(studio::permissions::error(
                                "PLACE_NOT_PUBLISHED",
                                "Open a Roblox place or pass experience_id.",
                            ));
                        }
                        work["args"]["open"] = engine.place["universeId"].clone();
                    }
                }
                let call = |engine: &mut Engine| {
                    if name == "request_permission_change" {
                        studio::permissions::change(engine, work, asked, timeout)
                    } else {
                        engine.studio_tool(work, timeout)
                    }
                };
                if let Some(engine) = &mut self.engine {
                    if !a["account"].is_null()
                        && let Some(now) = &self.works_as
                        && Some(now.id) != named.map(|a| a.id)
                    {
                        let now = &now.name;
                        return Err(format!("this place is open as {now}; close it first"));
                    }
                    call(engine)?
                } else {
                    self.works_as = named;
                    self.changes = None;
                    let mut start = self.start(&Value::Null, timeout, asked.from)?;
                    let result = call(&mut start);
                    start.shutdown()?;
                    result?
                }
            }
            "open_cloud_invoke" => {
                let method = text("method")?;
                let path = text("endpoint")?;
                if !path.starts_with('/')
                    || path.starts_with("//")
                    || path.contains(['\\', '#'])
                    || path
                        .split('?')
                        .next()
                        .unwrap()
                        .split('/')
                        .any(|p| p == "..")
                    || path.bytes().any(|b| b <= b' ' || b == 127)
                {
                    return Err("endpoint must be a path under https://apis.roblox.com".into());
                }
                let count = a["files"].as_array().map_or(0, Vec::len);
                if count > 5 || count != 0 && a["bodyEncoding"] == "json" {
                    return Err("up to five files can be sent with multipart".into());
                }
                if matches!(method, "GET" | "DELETE")
                    && (count != 0 || !a["body"].is_null() || a["bodyEncoding"] == "multipart")
                {
                    return Err(format!("{method} takes no body"));
                }
                if let Some(scopes) = a["scopes"].as_array()
                    && scopes.iter().any(|s| !s.is_string())
                {
                    return Err("scopes must be a list of strings".into());
                }
                let engine = self.engine()?;
                if !engine.place["placeId"].is_u64() || !engine.place["version"].is_null() {
                    return Err("Open Cloud needs an open Roblox place".into());
                }
                let mut args = a.clone();
                if count > 0 {
                    let grants = engine.upload_grants(timeout)?;
                    for file in args["files"].as_array_mut().unwrap() {
                        let path = file["path"].as_str().ok_or("file path is missing")?;
                        file["path"] = upload_path(path, &grants)?.into();
                    }
                }
                args["open"] = engine.place["universeId"].clone();
                args["place"] = engine.place["placeId"].clone();
                engine.studio_tool(json!({"name":name,"args":args}), timeout)?
            }
            "open" | "open_place" => {
                if self.engine.is_some() {
                    return Err("a place is already open; close it first".into());
                }
                if timeout.is_zero() {
                    return Err("timed out".into());
                }
                let mcp = name == "open_place";
                let (path, id) = if mcp {
                    if a["place_id"].is_null() == a["file_path"].is_null()
                        || a["place_id"].is_null() && !a["universe_id"].is_null()
                    {
                        return Err("give either place_id or file_path".into());
                    }
                    ("file_path", a["place_id"].as_u64())
                } else {
                    ("path", a["placeId"].as_u64())
                };
                let place = if let Some(id) = id {
                    let universe = match a["universeId"].as_u64() {
                        Some(id) => id,
                        None => renium_fetch::universe(id).map_err(|e| e.to_string())?,
                    };
                    if mcp && a["universe_id"].as_u64().is_some_and(|u| u != universe) {
                        return Err(format!("place {id} belongs to experience {universe}"));
                    }
                    let mut place = json!({ "placeId": id, "universeId": universe });
                    if a["version"].is_u64() {
                        place["version"] = a["version"].clone();
                    }
                    place
                } else {
                    let path = text(path)?;
                    if mcp {
                        let file = Path::new(path);
                        let ext = file
                            .extension()
                            .and_then(|s| s.to_str())
                            .unwrap_or_default();
                        if !file.is_absolute() && !path.starts_with('/')
                            || !ext.eq_ignore_ascii_case("rbxl")
                                && !ext.eq_ignore_ascii_case("rbxlx")
                        {
                            return Err("file_path needs an absolute .rbxl or .rbxlx path".into());
                        }
                    }
                    let path = whole(path)?;
                    if !Path::new(&path).is_file() {
                        return Err(format!("{path} is not a file"));
                    }
                    path.into()
                };
                self.changes = match a["changes"].as_str() {
                    Some(_) if !place.is_string() => {
                        return Err("changes needs the path of the place that they are of".into());
                    }
                    Some(file) => Some(whole(file)?.into()),
                    None => None,
                };
                let file = self.changes.as_deref();
                if let Some(file) = file.or_else(|| place.as_str().map(Path::new))
                    && let Some(why) = broken::place(file)
                {
                    let file = file.display();
                    return Err(format!("We could not open the place \"{file}\". {why}"));
                }
                self.works_as = self.account(&a["account"])?;
                let until = Instant::now() + timeout;
                let engine = self.start(&place, timeout, asked.from)?;
                self.engine = Some(self.up_to_date(engine, &place, until, asked.from)?);
                #[cfg(target_os = "macos")]
                let about = self.release.status()?;
                #[cfg(windows)]
                let about = {
                    let engine = self.engine()?;
                    let left = engine.left_before();
                    engine.mark();
                    let mut about = self.release.status()?;
                    if !left.is_empty() {
                        about["recovered"] = left.into();
                    }
                    about
                };
                let mut about = about;
                if mcp {
                    about["opened"] = true.into();
                    about["studio_id"] = self.studio.id.clone().into();
                    about["datamodel_type"] = "Edit".into();
                    if let Some(template) = about["place"]["templateId"].as_u64() {
                        about["template_id"] = template.into();
                        about["published"] = false.into();
                    } else if let Some(id) = id {
                        about["place_id"] = id.into();
                    } else {
                        about["file_path"] = place;
                    }
                }
                about
            }
            "search_asset"
            | "insert_asset"
            | "upload_image"
            | "submit_feedback"
            | "list_plugin_actions"
            | "open_plugin"
            | "list_plugin_guis" => self
                .engine()?
                .studio_tool(json!({"name":name, "args":a}), timeout)?,
            "wait_job_finished" => {
                // The caller's timeout is for the job. A zero-second poll still needs a reply.
                self.engine()?.studio_tool(
                    json!({"name":name, "args":a}),
                    timeout + Duration::from_secs(10),
                )?
            }
            "generate_animation_from_video" => self.animation_from_video(a)?,
            "generate_procedural_model"
            | "generate_scene"
            | "segment_mesh"
            | "auto_setup_avatar"
            | "generate_animation"
            | "generate_texture"
            | "generate_avatar"
            | "generate_material"
            | "generate_mesh" => self.generate(name, a)?,
            "run" => {
                let values = self.engine()?.run(text("code")?, on, timeout);
                let values = values.map_err(|e| match &e[..] {
                    "timed out" => "timed out, the code may still run".into(),
                    _ => e,
                })?;
                return Ok(Told {
                    about: json!({}),
                    values: Some(values),
                });
            }
            "play" => {
                let clients = a["clients"].as_u64().unwrap_or(1) as u8;
                let mode = match a["mode"].as_str().unwrap_or("solo") {
                    "solo" => PlayMode::Solo,
                    "run" => PlayMode::Run,
                    "server" => PlayMode::Server { clients },
                    other => return Err(format!("no test mode {other:?}")),
                };
                #[cfg(windows)]
                let timeout = a["timeout"].is_number().then_some(timeout);
                match self.engine()?.play(mode, timeout)? {
                    true => json!({ "ended": true }),
                    false => json!({}),
                }
            }
            "stop" => {
                self.engine()?
                    .stop_with_scripts(timeout, a["keepScripts"] == true)?;
                json!({})
            }
            "wait" => {
                if let Some(until) = a["until"].as_str() {
                    let code = format!("return not not ({until}\n)");
                    let engine = self.engine()?;
                    // If the player leaves or the test ends, never run the next
                    // evaluation in another player's game or in the edited place.
                    let side = engine.wait_side(on)?;
                    let left = || timeout.saturating_sub(asked.at.elapsed());
                    let mut checked = false;
                    while !left().is_zero() {
                        match engine.run(&code, Some(&side), left()) {
                            Ok(values) if values.get() == "[true]" => return Ok(json!({}).into()),
                            Ok(_) => checked = true,
                            Err(e) if e == "timed out" => break,
                            Err(e) if e == LEFT => {}
                            // The last poll can expire before Studio sees it, even after earlier replies.
                            Err(e) if checked && left().is_zero() && e.starts_with("timed out") => {
                                break;
                            }
                            Err(e) => return Err(e),
                        }
                        engine.wait(left().min(Duration::from_millis(50)))?;
                    }
                    if !checked {
                        return Err(format!("timed out before the first result for {until}"));
                    }
                    return Err(format!("still not true after {timeout:?}: {until}"));
                }
                self.engine()?.wait(seconds("seconds", 1.0))?;
                json!({})
            }
            "capture" | "draw" => {
                // The engine knows its own size, and that of a simulated device.
                let size = [0; 2];
                let path = match a["path"].as_str() {
                    _ if name == "draw" => String::new(),
                    Some(p) => whole(p)?,
                    None => {
                        let id = listen::token().map_err(|e| e.to_string())?;
                        temp_dir()
                            .join(format!("renium-{id}.png"))
                            .display()
                            .to_string()
                    }
                };
                let mut shot = match name {
                    "draw" => renium_headless::draw(a, size),
                    _ => renium_headless::capture(a, &path, size),
                };
                shot.linger_ms = a["linger"].as_f64().map_or(self.linger, millis);
                // Zero stops the wait for assets, but a panel can need a view switch.
                let timeout = timeout.max(Duration::from_secs(60));
                let panel = match shot.panel {
                    "" => String::new(),
                    panel => self.engine()?.panel(panel, on, timeout)?,
                };
                shot.panel = &panel;
                let id = self.engine()?.capture(shot, on)?;
                self.begun = Some((id, path));
                Value::Null
            }
            "finish" => {
                self.engine()?.finish(a)?;
                json!({})
            }
            "prepare" => {
                let folder = a["testCopy"].as_str().map(Path::new);
                let mode = a["mode"].as_str().unwrap_or_default();
                let clients = (mode == "server").then(|| a["clients"].as_u64().unwrap_or(1) as u8);
                self.engine()?.prepare(mode, folder, clients)?;
                if folder.is_some() && mode == "solo" {
                    json!({"testCopy":true,"soloTestCopy":true})
                } else if folder.is_some() {
                    json!({"testCopy":true})
                } else {
                    json!({})
                }
            }
            "adapter" => adapter::asked(timeout)?,
            "accounts" => json!({ "accounts": self.accounts()? }),
            "input" => {
                // JSONDecode drops nulls. Catch a missing event or coordinate before
                // Studio can play the rest of the sequence, including a key down.
                let fields = &takes["events"]["items"]["properties"];
                let batch = a["events"].as_array().ok_or("events is missing")?;
                for (i, event) in (1..).zip(batch) {
                    let Some(event) = event.as_object() else {
                        return Err(format!("event {i} is not an object; none was played"));
                    };
                    for (key, v) in event {
                        if fields.get(key).is_none()
                            || v.is_null()
                            || v.as_array()
                                .is_some_and(|pair| pair.iter().any(Value::is_null))
                        {
                            return Err(format!("event {i}: invalid {key}; none was played"));
                        }
                    }
                }
                let events = a["events"].to_string();
                let panel = a["panel"].as_str();
                let result = self.engine()?.input(&events, panel, on, asked.at + timeout);
                result.map_err(|e| match &e[..] {
                    "timed out" => "timed out, the input may still take effect".into(),
                    _ => e,
                })?;
                json!({})
            }
            "plugins" => self.engine()?.plugins(on, timeout)?,
            "managePlugin" => {
                let action = text("action")?;
                let asset = a["asset"].as_u64().ok_or("asset is missing")?;
                self.engine()?
                    .manage_plugin(json!({ "action": action, "asset": asset }), timeout)?
            }
            "secrets" => self.engine()?.secrets(a, timeout)?,
            "complete" => self.engine()?.complete(timeout)?,
            "look" => {
                let shows = self.engine()?.look(a["panel"].as_str(), on, timeout)?;
                json!({ "shows": shows })
            }
            "press" => self
                .engine()?
                .press(text("id")?, &a["saveAs"], on, timeout)?,
            "save_place" => {
                let engine = self.engine()?;
                let now = engine::status()?;
                let mut result = if now["play"] != "Stopped" {
                    json!({"status":"Busy","message":"Stop the playtest before saving."})
                } else if engine.place.is_string() {
                    let status = if now["unsaved"] == true {
                        engine.save(None, timeout)?;
                        "Saved"
                    } else {
                        "NotNeeded"
                    };
                    json!({"status":status,"location":"LocalFile","filePath":engine.place})
                } else if engine.place["placeId"].is_u64() && engine.place["version"].is_null() {
                    engine.save_version(&a["notes"], timeout)?
                } else {
                    json!({"status":"NeedsUserAction","location":"Unsaved","message":"Use save with a path to save this copy."})
                };
                if a["notes"].is_string() && result["notesSaved"].is_null() {
                    result["notesSaved"] = false.into();
                    result["notesError"] = "No Roblox version was saved.".into();
                }
                #[cfg(windows)]
                engine.mark();
                result
            }
            "save" => {
                let path = a["path"].as_str();
                let name = path.and_then(|p| p.rsplit(std::path::is_separator).next());
                if matches!(name, Some("" | "." | "..")) {
                    return Err("save needs a file name after the folder".into());
                }
                let path = path.map(whole).transpose()?;
                let engine = self.engine()?;
                engine.save(path, timeout)?;
                #[cfg(windows)]
                engine.mark();
                json!({ "place": engine.wrote })
            }
            "publish" => {
                let to = match (a["universeId"].as_u64(), a["placeId"].as_u64()) {
                    (Some(universe), Some(place)) => Some([universe, place]),
                    (None, None) => None,
                    _ => return Err("placeId and universeId go together".into()),
                };
                let live = a["live"].as_bool().unwrap_or(true);
                let engine = self.engine()?;
                engine.publish(to, live, timeout)?;
                #[cfg(windows)]
                engine.mark();
                json!({ "place": engine.place, "live": live })
            }
            "teamCreate" => {
                let on = a["on"].as_bool().ok_or("on is missing")?;
                let until = Instant::now() + timeout;
                let engine = self.engine()?;
                let done = engine.team_create(on, timeout)?;
                let place = engine.place.clone();
                if let Some(engine) = self.engine.take() {
                    self.engine = Some(match done {
                        true => self.up_to_date(engine, &place, until, asked.from)?,
                        false => self.out_of_team(engine, &place, until, asked.from)?,
                    });
                }
                self.release.status()?
            }
            "status" => self.release.status()?,
            "close" | "close_place" => {
                if name == "close_place"
                    && !self.engine()?.team
                    && engine::status()?["unsaved"] == true
                    && a["discard_unsaved_changes"] != true
                {
                    return Err("save first or pass discard_unsaved_changes to drop changes".into());
                }
                self.closed = name == "close";
                let mut result = if self.closed {
                    json!({})
                } else {
                    json!({"closed":true})
                };
                #[cfg(windows)]
                self.settle(asked.at + timeout, asked.from)?;
                if let Some(mut engine) = self.engine.take() {
                    engine.shutdown()?;
                    let output = engine.output.take();
                    if !output.is_empty() {
                        result["output"] = output.into();
                    }
                }
                result
            }
            _ => return Err(format!("no tool {name:?}")),
        };
        Ok(about.into())
    }

    /// The answer to a request that asked for a tool: what it returned with the time it took and
    /// what the engine printed; for a failure, only the errors.
    fn told(&mut self, asked: &Asked, result: Result<Told, String>) -> Result<Told, Failure> {
        let (name, args) = listen::tool(&asked.request);
        let restore = asked.camera.get().map(|on| self.restore_camera(on));
        let result = result.and_then(|mut out| {
            restore.transpose()?;
            match name {
                "screen_capture" => out.about["capture_id"] = args["capture_id"].clone(),
                "subagent" if args["subagent_type"] == "screen_capture" => {
                    let path = out.about["path"].as_str().ok_or("Missing screenshot")?;
                    return self.describe_view(path, args, asked).map(Into::into);
                }
                _ => {}
            }
            Ok(out)
        });
        let notice = self.release.notice(name, result.is_err());
        Self::report(self.engine.as_mut(), asked.at, asked.mcp, result, notice)
    }

    fn report(
        engine: Option<&mut Engine>,
        at: Instant,
        mcp: bool,
        result: Result<Told, String>,
        notice: Option<String>,
    ) -> Result<Told, Failure> {
        let mut result = match result {
            Ok(mut out) => {
                out.about["ms"] = json!(at.elapsed().as_millis() as u64);
                let output = engine.map_or(Vec::new(), |e| e.output.take());
                if !output.is_empty() {
                    out.about["output"] = output.into();
                }
                Ok(out)
            }
            Err(e) => Err(engine
                .map_or(Vec::new(), |e| e.output.errors())
                .iter()
                .fold(e, |e, o| e + "\n" + o["text"].as_str().unwrap_or_default())),
        };
        if !mcp {
            if let Some(text) = notice {
                match &mut result {
                    Ok(out) => out.about["update"] = text.into(),
                    Err(e) => *e += &format!("\n{text}"),
                }
            }
            return result.map_err(|e| (-32000, e));
        }
        // MCP's result for a tool, with the picture of a single capture.
        let mut content = vec![json!({ "type": "text", "text": match &result {
            Ok(v) if v.about["text"].is_string() => v.about["text"].as_str().unwrap().to_owned(),
            Ok(v) => serde_json::to_string(v).expect("every key is a text"),
            Err(e) => e.clone(),
        } })];
        if let Ok(v) = &result
            && v.about["frames"] == 1
            && let Ok(png) = std::fs::read(v.about["path"].as_str().unwrap_or_default())
        {
            use base64::Engine as _;
            let data = base64::engine::general_purpose::STANDARD.encode(png);
            content.push(json!({ "type": "image", "mimeType": "image/png", "data": data }));
        }
        if let Some(text) = notice {
            content.push(json!({ "type": "text", "text": text }));
        }
        let mut reply = json!({ "content": content, "isError": result.is_err() });
        if let Ok(mut told) = result
            && let Some(data) = told.about.get_mut("structuredContent")
        {
            reply["structuredContent"] = data.take();
        }
        Ok(reply.into())
    }

    /// Do the request; none while its capture runs.
    fn answer(&mut self, asked: &Asked) -> Option<Result<Told, Failure>> {
        let (method, params) = (&asked.request["method"], &asked.request["params"]);
        let (name, arguments) = match method.as_str().unwrap_or_default() {
            "initialize" => {
                return Some(Ok(json!({
                    "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "rodium", "version": release_name(self.release.running) },
                })
                .into()));
            }
            "ping" => return Some(Ok(json!({}).into())),
            "tools/list" => return Some(Ok(json!({ "tools": tools() }).into())),
            _ => listen::tool(&asked.request),
        };
        let result = if studio::named(name) {
            self.studio_call(name, arguments, asked)
        } else {
            self.tool(name, arguments, asked)
        };
        if (studio::named(name) || matches!(name, "open" | "play" | "run" | "input" | "press"))
            && result.is_ok()
            && let Some(engine) = &mut self.engine
        {
            engine.acted = Instant::now();
        }
        #[cfg(target_os = "macos")]
        let result = if let ("run" | "input" | "press", Some(engine)) = (name, &mut self.engine) {
            engine
                .finish_files(&arguments["files"], result.is_ok())
                .and(result)
        } else {
            result
        };
        #[cfg(windows)]
        if let ("run" | "input" | "press", Some(engine)) = (name, &mut self.engine)
            && engine.files.take().is_some_and(|files| !files.is_empty())
            && result.is_ok()
        {
            engine.print(json!({ "level": "warning", "from": "headless",
                "text": "No file dialog opened. The supplied `files` were unused." }));
        }
        let result = result.map_err(|e| {
            let busy = self.engine.as_ref().filter(|_| e.contains("timed out"));
            match busy.and_then(Engine::busy) {
                Some(busy) => format!("{e}; {busy}"),
                None => e,
            }
        });
        let ended = self.engine.as_mut().and_then(Engine::yield_room);
        let result = ended.map_or(result, Err);
        self.begun.is_none().then(|| self.told(asked, result))
    }
}

/// A request at work.
struct Asked {
    /// Where this request temporarily moved the camera, until the capture answers.
    camera: std::cell::OnceCell<&'static str>,
    request: Value,
    at: Instant,
    mcp: bool,
    from: u64,
    answer: listen::Answer,
    form: Option<listen::Form>,
}

impl Asked {
    /// Whether somebody still reads, tried once a second with a space, which starts no other reply.
    fn listening(&self, last: &mut Instant) -> bool {
        if last.elapsed() < Duration::from_secs(1) {
            return true;
        }
        *last = Instant::now();
        (self.answer)(" ").is_ok()
    }
}

/// The newest engine bundle in the folder that holds this program's `bin`, as our test releases have
/// it.
fn shipped_bundle() -> Option<PathBuf> {
    let program = std::env::current_exe().ok()?;
    let bin = program.parent().filter(|dir| dir.ends_with("bin"))?;
    newest_bundle(bin.parent()?)
}

fn newest_bundle(release: &Path) -> Option<PathBuf> {
    // Both a .partial being prepared and a .stale being retired can still
    // have a manifest. Only the four numbers name a finished release.
    std::fs::read_dir(release)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let version = name
                .to_str()?
                .split('.')
                .map(str::parse)
                .collect::<Result<Vec<u32>, _>>()
                .ok()?;
            (version.len() == 4 && e.path().join("manifest.json").is_file())
                .then(|| (version, e.path()))
        })
        .max()
        .map(|(_, dir)| dir)
}

#[test]
fn newest_complete_release() {
    let root = tempfile::tempdir().unwrap();
    for name in ["0.9.0.1", "0.10.0.1", "0.11.0.1.partial", "0.12.0.1.stale"] {
        let dir = root.path().join(name);
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("manifest.json"), "{}").unwrap();
    }
    assert_eq!(
        newest_bundle(root.path()),
        Some(root.path().join("0.10.0.1"))
    );
}

fn millis(seconds: f64) -> u32 {
    (seconds * 1000.0) as u32
}

const HELP: &str = include_str!("help.txt");

/// The options but those of `Session`.
struct Listen {
    file: PathBuf,
    idle: Duration,
}

fn main() {
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some(renium_headless::renewals::ARGUMENT) {
        return renium_headless::renewals::run();
    }
    if let Err(e) = run() {
        eprintln!("rodium: {e}");
        std::process::exit(1);
    }
}

// A cached sign-in can be renewed while Studio opens. Let it finish and
// close through Engine::drop, even when the caller interrupts the driver.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// Before another start after one without an answer from Roblox.
const AGAIN: Duration = Duration::from_secs(2);

/// Why nothing could begin while Roblox did not answer, or a proxy answered instead.
fn unreached(refusal: Option<u32>) -> String {
    match refusal {
        Some(407) => "timed out: the proxy asks for a user name and a password. HTTPS_PROXY can have them: http://NAME:PASSWORD@HOST:PORT".into(),
        Some(renium_ipc::UNTRUSTED) => "a proxy or a filter in this network answers in Roblox's place, with a certificate that Studio doesn't trust. SSL_CERT_FILE can name a file with the certificates to trust.".into(),
        Some(answer) => format!("timed out: the proxy answers {answer} instead of letting Studio through to Roblox"),
        None => "timed out: Roblox does not answer. Check your internet connection and try again.".into(),
    }
}

fn check_stop(asker: Option<u64>, grace: Option<Duration>) -> Result<(), String> {
    if asker.is_some() && INTERRUPTED.load(Ordering::Relaxed) {
        return Err("interrupted".into());
    }
    let Some(from) = asker else {
        return Ok(());
    };
    // `close` ends the place with or without a test. It must not wait minutes for a start that hangs.
    if listen::stopped_for(from, grace.unwrap_or(listen::STOP_GRACE), true) {
        return Err("somebody else closed the place".into());
    }
    if grace.is_some_and(|grace| listen::stopped_for(from, grace, false)) {
        return Err("somebody else stopped the test".into());
    }
    if listen::abandoned(from) {
        return Err("whoever asked for it is gone".into());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn catch_interrupts() {
    extern "C" fn interrupt(_: libc::c_int) {
        INTERRUPTED.store(true, Ordering::Relaxed);
    }
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: the handler only stores to a static lock-free atomic.
        unsafe { libc::signal(signal, interrupt as *const () as libc::sighandler_t) };
    }
}

#[cfg(windows)]
fn catch_interrupts() {
    use windows_sys::Win32::System::Console::{
        CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler,
    };
    unsafe extern "system" fn interrupt(event: u32) -> i32 {
        // The others are the end of the console or of the session.
        if !matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT) {
            last_moment();
        }
        INTERRUPTED.store(true, Ordering::Relaxed);
        1
    }
    // SAFETY: the callback lives for the process. A driver launched
    // without a console has no control events to handle.
    unsafe { SetConsoleCtrlHandler(Some(interrupt), 1) };
}

/// Windows ends this program in a moment.
#[cfg(windows)]
static ENDS: AtomicBool = AtomicBool::new(false);

/// Windows waits for some 5 s until whoever it told of the end is ready, and then ends the program.
#[cfg(windows)]
fn last_moment() -> ! {
    ENDS.store(true, Ordering::Relaxed);
    INTERRUPTED.store(true, Ordering::Relaxed);
    loop {
        std::thread::park();
    }
}

/// Only a program with a window hears that somebody signs out or shuts the computer down.
#[cfg(windows)]
fn watch_session() {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::Threading::SetProcessShutdownParameters;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    unsafe extern "system" fn hears(
        window: HWND,
        message: u32,
        ends: WPARAM,
        how: LPARAM,
    ) -> LRESULT {
        if message == WM_ENDSESSION && ends != 0 {
            last_moment();
        }
        // SAFETY: the message as it came.
        unsafe { DefWindowProcW(window, message, ends, how) }
    }
    let (made, ready) = std::sync::mpsc::channel();
    let window = move || {
        let name = windows_sys::w!("rodium");
        // SAFETY: a class and a window of this thread, which lives as long as the program.
        unsafe {
            // Before the engine, which belongs to the same session.
            SetProcessShutdownParameters(0x3ff, 0);
            let mut class: WNDCLASSW = std::mem::zeroed();
            class.lpfnWndProc = Some(hears);
            class.lpszClassName = name;
            RegisterClassW(&class);
            let (none, no) = (std::ptr::null_mut(), std::ptr::null());
            CreateWindowExW(0, name, name, 0, 0, 0, 0, 0, none, none, none, no);
            let _ = made.send(());
            let mut message = std::mem::zeroed();
            while GetMessageW(&mut message, none, 0, 0) > 0 {
                DispatchMessageW(&message);
            }
        }
    };
    // Wine has no such end. An engine's own window station comes later and must not get this window.
    if renium_ipc::linux::processes().is_none()
        && (std::thread::Builder::new().stack_size(64 << 10))
            .spawn(window)
            .is_ok()
    {
        let _ = ready.recv();
    }
}

/// Whether this build works here, before anybody depends on it (docs/updates.md).
fn attempt(session: &mut Session, update: bool) -> Result<(), Box<dyn std::error::Error>> {
    catch_interrupts();
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("empty.rbxlx");
    let saved = dir.path().join("saved.rbxl");
    std::fs::write(&file, br#"<roblox version="4"></roblox>"#)?;
    session.left = dir.path().into();
    (session.trace, session.own_plugins) = (None, false);
    session.plugins.clear();
    if !session.sign_in {
        session.works_as = session.account(&Value::Null)?;
    }
    // Allow the same time as on Windows for a person to finish browser sign-in.
    let seconds = if session.sign_in { 1800 } else { 120 };
    let opened = session.open_place(
        &file.to_string_lossy().into(),
        Duration::from_secs(seconds),
        0,
        (update || !session.sign_in).then_some(Trial {
            saved: &saved,
            play: update,
        }),
    );
    // It can be renewing the saved sign-in, which would be lost if Studio ended now.
    #[cfg(target_os = "macos")]
    if let Some(mut engine) = session.expired_open.take() {
        engine.finish_startup();
    }
    opened?;
    Ok(())
}

// The browser can succeed in one process before Studio saves the session.
// Check what a normal launch will see, without invoking the browser again.
fn check_saved_session(session: &mut Session) -> Result<(), Box<dyn std::error::Error>> {
    session.sign_in = false;
    attempt(session, false)
        .map_err(|why| format!("Studio could not reopen the saved session ({why})").into())
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "macos")]
    installed::forward()?;
    let mut session = Session {
        release: Release::current(),
        bundle: shipped_bundle(),
        size: (1920, 1080),
        trace: None,
        plugins: Vec::new(),
        #[cfg(target_os = "macos")]
        native_helper: None,
        own_plugins: true,
        sign_in: false,
        #[cfg(windows)]
        here: true,
        account: None,
        works_as: None,
        left: temp_dir(),
        changes: None,
        engine: None,
        #[cfg(windows)]
        adrift: None,
        #[cfg(target_os = "macos")]
        expired_open: None,
        begun: None,
        closed: false,
        agent: false,
        studio: studio::Studio::new()?,
        linger: 10_000,
    };
    let (mut port, mut idle) = (None, Duration::from_secs(600));
    let (mut version, mut trial, mut list) = (false, false, false);
    #[cfg(target_os = "macos")]
    let mut helper = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        #[cfg(target_os = "macos")]
        if arg == "--install" {
            let host = installed::bundle()?.join("rodium");
            println!("Installed {}", host.display());
            return Ok(());
        }
        #[cfg(target_os = "macos")]
        if arg == "--plugin-flags" {
            return engine::plugin_flags(args);
        }
        #[cfg(target_os = "macos")]
        if arg == "--patch-text" {
            return engine::patch_text(args);
        }
        #[cfg(target_os = "macos")]
        if arg == "--patch-tree" {
            return engine::patch_tree(args);
        }
        if arg == "--help" || arg == "-h" {
            print!("{HELP}");
            return Ok(());
        }
        if arg == "--version" {
            version = true;
            continue;
        }
        if arg == "--keep-up" {
            installed::update(args.next().as_deref())?;
            return Ok(());
        }
        if arg == "--adapter" {
            println!("{}", adapter::asked(Duration::from_secs(60))?);
            return Ok(());
        }
        if arg == "--probe-adapter" {
            println!("{}", adapter::found()?);
            return Ok(());
        }
        if arg == "--try" {
            trial = true;
            break;
        }
        if arg == "--sign-in" {
            session.sign_in = true;
            continue;
        }
        if arg == "--add-account" {
            (session.sign_in, session.works_as) = (true, Some(NEW.clone()));
            continue;
        }
        #[cfg(windows)]
        if arg == "--no-browser" {
            session.here = false;
            continue;
        }
        if arg == "--accounts" {
            list = true;
            continue;
        }
        if arg == "--no-plugins" {
            session.own_plugins = false;
            continue;
        }
        let value = args.next().ok_or_else(|| format!("{arg} needs a value"))?;
        let duration = || {
            value
                .parse()
                .ok()
                .and_then(|s| Duration::try_from_secs_f64(s).ok())
                .ok_or_else(|| format!("{arg} needs a nonnegative duration in seconds"))
        };
        match arg.as_str() {
            "--bundle" => session.bundle = Some(std::path::absolute(value)?),
            "--size" => {
                let size = value
                    .split_once('x')
                    .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
                session.size = match size {
                    // Studio on Windows never finishes drawing a single pixel.
                    Some((1, 1)) if cfg!(windows) => {
                        return Err("--size needs more than one pixel".into());
                    }
                    Some(size @ (1..=16384, 1..=16384)) => size,
                    _ => return Err("--size is WIDTHxHEIGHT, 1 to 16384 pixels per side".into()),
                };
            }
            "--linger" => {
                session.linger = duration()?
                    .as_millis()
                    .try_into()
                    .map_err(|_| "--linger is too long")?;
            }
            "--trace" => session.trace = Some(value.into()),
            "--account" => session.account = Some(value),
            "--plugin" => session.plugins.push(value.into()),
            #[cfg(target_os = "macos")]
            "--native-helper" => helper = Some(value.into()),
            "--listen" => port = Some(std::path::absolute(value)?),
            "--idle" => idle = duration()?,
            _ => return Err(format!("unknown option {arg}, see rodium --help").into()),
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(file) = helper {
        let bundle = session
            .bundle
            .clone()
            .map_or_else(|| installed::location(false), Ok)?;
        session.native_helper = Some(engine::NativeHelper::new(file, &bundle)?);
    }
    #[cfg(windows)]
    if session.bundle.is_none()
        && let Some(newer) = installed::newer()
        && let Ok(status) = Command::new(newer)
            .args(std::env::args_os().skip(1))
            .status()
    {
        std::process::exit(status.code().unwrap_or(1));
    }
    if version {
        match installed::number() {
            0 => println!("Rodium, compiled from its source"),
            n => println!("Rodium {}", release_name(n)),
        }
        return Ok(());
    }
    if trial {
        attempt(&mut session, true)?;
        #[cfg(windows)]
        installed::offer_command();
        return Ok(());
    }
    if list {
        let all = session.accounts()?;
        if all.is_empty() {
            let command = Account::sign_in(None);
            println!("Nobody is signed in to Studio here. Sign in with {command}");
        }
        for Account { id, name, default } in all {
            let note = if default { "  the default" } else { "" };
            println!("{name}  {id}{note}");
        }
        return Ok(());
    }
    if session.account.is_some() {
        // A name that is wrong is told now, not with the first place.
        let named = session.account(&Value::Null)?;
        session.works_as = session.works_as.or(named);
    }
    if session.sign_in && (cfg!(windows) || port.is_none() || session.works_as.is_some()) {
        return sign_in(&mut session).inspect_err(|_| session.failed_open());
    }
    run_session(session, port, idle)
}

fn sign_in(session: &mut Session) -> Result<(), Box<dyn std::error::Error>> {
    let before = session.accounts()?;
    let asked = session.works_as.clone();
    #[cfg(windows)]
    let id = {
        let mut bundle = session.bundle.clone().map_or_else(installed::bundle, Ok)?;
        let mut tried = Vec::new();
        // The page and its browser have to be cleared away.
        catch_interrupts();
        let id = loop {
            let mut engine = Engine::start(
                &bundle,
                session.size,
                session.trace.as_deref(),
                &[],
                false,
                true,
                asked.as_ref(),
                temp_dir(),
                &Value::Null,
                None,
                Some(0),
            )?;
            engine.here = session.here && page::here().is_some();
            match engine.sign_in() {
                Ok(id) => break id,
                Err(why) if engine.unusable() == Some(installed::REFUSED) => {
                    bundle = session.another(engine, why, bundle, &mut tried)?.0;
                }
                // Studio's own words blame the connection.
                Err(_) if engine.distrusts.is_some() && engine.gone.is_some() => {
                    return Err(engine.unreached().into());
                }
                Err(why) => return Err(why.into()),
            }
        };
        if session.bundle.is_some() {
            session.bundle = Some(bundle);
        }
        id
    };
    #[cfg(target_os = "macos")]
    let id = {
        attempt(session, false)?;
        // Its Studio has ended, and keeps nothing any more.
        accounts::signed_in(&session.home()?, asked.is_some())?
    };
    session.account = Some(id.to_string());
    check_saved_session(session)?;
    let now = session
        .works_as
        .take()
        .ok_or("Studio did not keep the sign-in")?;
    let name = &now.name;
    println!("{name} is signed in here.");
    let asked = asked.filter(|a| a.id != 0);
    if let Some(Account { name: other, .. }) = asked.filter(|a| a.id != id) {
        return Err(format!("that was {name}, not {other}. Sign in again as {other}").into());
    }
    let another = before.iter().any(|a| a.id != id);
    if !now.default {
        println!(
            "To work as {name}: --account {name}, or \"account\": \"{name}\" when you open a place."
        );
    } else if !another {
        println!("Another account can be signed in beside it with --add-account.");
    }
    Ok(())
}

fn run_session(
    mut session: Session,
    port: Option<PathBuf>,
    idle: Duration,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(folder) = port.as_ref().and_then(|file| file.parent()) {
        session.left = folder.into();
    }
    if let Some(file) = &port {
        let _ = listen::NOTE.set(noted(file));
    }
    let port = port.map(|file| Listen { file, idle });
    let mut result = serve(&mut session, port.as_ref());
    #[cfg(windows)]
    if let Some(adrift) = session.adrift.take() {
        result = result.and(match &port {
            Some(Listen { file, .. }) => note(file, adrift.copy(), None).map_err(Into::into),
            None => adrift.left().map_err(Into::into),
        });
    } else if port.is_none()
        && (session.agent || ENDS.load(Ordering::Relaxed))
        && let Some(engine) = &mut session.engine
    {
        engine.leave(Duration::from_secs(60));
    }
    if port.is_some() {
        listen::flush(listen::REPLY_WAIT);
    } else if result.is_ok() {
        result = match listen::flush(listen::REPLY_WAIT) {
            true => stdout_reads(),
            false => Err(NOT_READ.into()),
        };
    }
    if let Some(Listen { file, .. }) = port {
        // A replacement driver may already have announced itself while this one was closing.
        let ours = match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice::<Value>(&bytes)
                .is_ok_and(|v| v["pid"] == std::process::id()),
            Err(e) if e.kind() == ErrorKind::NotFound => result.is_err(),
            Err(e) => return result.and(Err(e.into())),
        };
        if !ours {
            return result;
        }
        match &result {
            Ok(()) => std::fs::remove_file(file)?,
            Err(e) => listen::tell(&file, &json!({ "error": e.to_string() }))
                .map_err(|write| format!("{e}. Could not write {}: {write}", file.display()))?,
        }
    }
    result
}

fn reported_seconds() -> f64 {
    let status = engine::status().unwrap_or_default();
    let each = status["processes"].as_array().into_iter().flatten();
    each.filter_map(|p| p["cpu_ms"].as_f64()).sum::<f64>() / 1000.0
}

/// CPU time of the editor and its test together, compared with half this computer's capacity.
fn uses_most_processors(previous: &mut Option<(Instant, f64)>, worked: f64) -> bool {
    let now = (Instant::now(), worked);
    let before = previous.replace(now).unwrap_or(now);
    let all = std::thread::available_parallelism().map_or(1, usize::from) as f64;
    now.1 - before.1 > (now.0 - before.0).as_secs_f64() * all / 2.0
}

/// The newest complete copy. Studio first reserves the final name with an empty file,
/// then replaces it with a temporary file whose suffix contains letters.
fn latest_recovery(dir: &Path) -> Option<(std::time::SystemTime, PathBuf)> {
    let whole = |file: std::fs::DirEntry| {
        let name = file.file_name().into_string().ok()?;
        // The Mac also keeps a link to a completed manual save until it reaches its destination.
        if !(cfg!(target_os = "macos") && matches!(name.as_str(), "Renium.rbxl" | "Renium.rbxlx")) {
            let (_, number) = name.strip_suffix(".rbxl")?.rsplit_once('_')?;
            number.parse::<u32>().ok()?;
        }
        let meta = file.metadata().ok()?;
        if meta.len() == 0 {
            return None;
        }
        Some((meta.modified().ok()?, file.path()))
    };
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(whole)
        .max()
}

#[test]
fn a_crash_while_making_a_recovery_copy() {
    let dir = tempfile::tempdir().unwrap();
    let last = dir.path().join("Place_AutoRecovery_0.rbxl");
    std::fs::write(&last, []).unwrap();
    std::fs::write(
        dir.path()
            .join("Place_AutoRecovery_0_AutoRecovery_a12bcd.rbxl"),
        b"partial",
    )
    .unwrap();
    assert!(latest_recovery(dir.path()).is_none());
    std::fs::write(&last, b"complete").unwrap();
    assert_eq!(latest_recovery(dir.path()).unwrap().1, last);
}

fn noted(file: &Path) -> PathBuf {
    let mut note = file.as_os_str().to_owned();
    note.push(".recovered");
    note.into()
}

/// Beside the port's `file`, where the changes of its place are that were not saved.
fn note(file: &Path, rescued: Option<Value>, ended: Option<&str>) -> Result<(), String> {
    let Some(about) = rescued else {
        return Ok(());
    };
    listen::tell(&noted(file), &about).map_err(|e| {
        // An engine error already gives the path and the age of the copy.
        let copy = about["copy"].as_str().unwrap_or_default();
        let why = match ended {
            Some(error) => error.to_owned(),
            None => format!("recovery copy at {copy}"),
        };
        format!("{why}. Could not write {}.recovered: {e}", file.display())
    })
}

#[test]
fn missing_listener_folder_still_reports_the_copy() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gone/port");
    let saved = Some(json!({"copy": "edits.rbxl"}));
    let idle = note(&file, saved.clone(), None).unwrap_err();
    assert!(idle.contains("edits.rbxl") && idle.contains("port.recovered"));
    let reason = "out of memory, copy at edits.rbxl";
    let error = note(&file, saved, Some(reason)).unwrap_err();
    assert!(error.contains(reason));
}

/// A request we'll refuse must not interrupt a script on another connection.
fn interrupts(request: &listen::Request) -> bool {
    let (name, args) = listen::tool(&request.value);
    matches!(name, "stop" | "close") && Session::validate(name, args, &request.value).is_ok()
}

#[test]
fn close_ends_what_another_connection_waits_for() {
    let grace = Some(Duration::ZERO);
    listen::STOPS
        .lock()
        .unwrap()
        .push((901, Instant::now() - listen::STOP_GRACE, true));
    let told = [(901, grace), (902, None), (902, grace)].map(|(who, g)| check_stop(Some(who), g));
    listen::STOPS.lock().unwrap().retain(|s| s.0 != 901);
    let closed = Err("somebody else closed the place".to_owned());
    assert_eq!(told, [Ok(()), closed.clone(), closed]);
}

#[test]
fn only_a_valid_stop_or_close_can_interrupt_another_connection() {
    let stop = |line: &[u8]| interrupts(&listen::Request::new(line, 1, Box::new(|_| Ok(()))));
    assert!(!stop(br#"{"method":"ping","params":{"name":"stop"}}"#));
    assert!(!stop(br#"{"method":"stop","params":{"keepScripts":1}}"#));
    assert!(!stop(
        br#"{"method":"tools/call","params":{"name":"stop","oops":true}}"#
    ));
    assert!(stop(br#"{"method":"tools/call","params":{"name":"stop"}}"#));
    assert!(stop(br#"{"method":"stop"}"#));
    assert!(stop(br#"{"method":"close"}"#));
    assert!(!stop(br#"{"method":"close","params":{"save":true}}"#));
    assert!(!stop(br#"{"method":"save"}"#));
}

#[test]
fn timing_and_recording_arguments_are_not_silently_changed() {
    for (name, args) in [
        ("wait", json!({"seconds": -1})),
        ("draw", json!({"seconds": 86401})),
        ("capture", json!({"fps": 0})),
        ("capture", json!({"frames": 0})),
    ] {
        assert!(Session::validate(name, &args, &Value::Null).is_err());
    }
}

/// Since when the caller has left a reply on stdout unread, or why it gets no more.
static STDOUT: Mutex<Result<Option<Instant>, ErrorKind>> = Mutex::new(Ok(None));
const NOT_READ: &str = "nobody read the reply on stdout for a minute";

fn to_stdout(line: &[u8]) -> std::io::Result<()> {
    *STDOUT.lock().unwrap() = Ok(Some(Instant::now()));
    let mut out = std::io::stdout().lock();
    let written = out.write_all(line).and_then(|_| out.flush());
    let told = written.as_ref().map(|_| None).map_err(|e| e.kind());
    *STDOUT.lock().unwrap() = told;
    written
}

/// A caller that is gone, or stops reading halfway through a reply, needs no Studio.
fn stdout_reads() -> Result<(), Box<dyn std::error::Error>> {
    match *STDOUT.lock().unwrap() {
        Ok(Some(since)) if since.elapsed() >= listen::REPLY_WAIT => Err(NOT_READ.into()),
        Ok(_) => Ok(()),
        Err(e) => Err(std::io::Error::from(e).into()),
    }
}

/// Do the requests, one after another, until nobody can ask any more.
fn serve(session: &mut Session, port: Option<&Listen>) -> Result<(), Box<dyn std::error::Error>> {
    catch_interrupts();
    #[cfg(windows)]
    watch_session();
    // Keep a long batch from filling the queue ahead of every other client.
    let (sender, requests) = std::sync::mpsc::sync_channel::<listen::Request>(16);
    let pending = Arc::new(Mutex::new(0usize));
    let send = |asked: &Asked, result| {
        if port.is_some() {
            *pending.lock().unwrap() -= 1;
        }
        (asked.answer)(&reply(&asked.request["id"], result))
    };
    let status = |request: listen::Request, release: &Release| {
        let now = Session::validate("status", &request.value["params"], &request.value)
            .and_then(|_| release.status())
            .map_err(|e| (-32000, e));
        let _ = (request.answer)(&reply(&request.value["id"], now));
    };
    if let Some(Listen { file, idle }) = port {
        listen::QUEUE.lock().unwrap().idle = *idle;
        let pending = pending.clone();
        let release = session.release.clone();
        let take = move |request: listen::Request| {
            if request.value.get("id").is_none() {
                return;
            }
            let mut pending = pending.lock().unwrap();
            // While another request runs it already services the engine's pipe.
            if request.value["method"] == "status"
                && (*pending != 0
                    || cfg!(target_os = "macos")
                    || installed::PREPARING.lock().unwrap().is_some())
            {
                drop(pending);
                status(request, &release);
                return;
            }
            // An idle MCP status also collects output. While busy, leave it for
            // the request that produced it and answer from the same snapshot.
            if *pending != 0 && request.is("status") {
                drop(pending); // A full queue still needs the receiver to answer.
                let at = Instant::now();
                let (name, args) = listen::tool(&request.value);
                let now = Session::validate(name, args, &request.value)
                    .and_then(|_| release.status())
                    .map(Told::from);
                let result = Session::report(None, at, true, now, None);
                let _ = (request.answer)(&reply(&request.value["id"], result));
            } else {
                if interrupts(&request) {
                    let stop = (request.from, Instant::now(), request.is("close"));
                    listen::STOPS.lock().unwrap().push(stop);
                }
                *pending += 1;
                drop(pending);
                listen::QUEUE.lock().unwrap().waiting.push(request.from);
                let _ = sender.send(request);
            }
        };
        #[cfg(target_os = "macos")]
        let native = session
            .native_helper
            .as_ref()
            .map(|helper| helper.dir.as_path());
        #[cfg(windows)]
        let native = None;
        listen::start_in(file, native, take).map_err(|e| format!("{}: {e}", file.display()))?;
        #[cfg(windows)]
        if let Some(copy) = installed::initial_copy()? {
            session.bundle.get_or_insert(copy);
        }
    } else {
        let answer = listen::in_order(to_stdout, Arc::default());
        std::thread::spawn(move || {
            let mut forms = listen::Forms::default();
            for line in std::io::stdin().lock().split(b'\n').map_while(Result::ok) {
                let mut request = listen::Request::new(&line, 0, Box::new(answer.clone()));
                if forms.receive(&mut request, answer.clone()) {
                    let _ = sender.send(request);
                }
            }
        });
    }
    let mut used = listen::awake();
    // Captures at work, by their number in the engine, and the requests that wait for a turn.
    let mut captures: Vec<(u64, String, Asked, Instant)> = Vec::new();
    let mut waiting: VecDeque<listen::Request> = VecDeque::new();
    loop {
        if port.is_none() {
            stdout_reads()?;
        }
        // A plugin can start a test too, and its processes wait for this program.
        let mut ended: HashMap<_, _> = match &mut session.engine {
            Some(engine) => engine.captured().into_iter().collect(),
            None => HashMap::new(),
        };
        if let Some(engine) = &mut session.engine
            && let Some(text) = engine.yield_room()
        {
            engine.print(json!({ "level": "error", "from": "headless", "text": text }));
        }
        let gone = session.engine.as_ref().and_then(|e| e.gone.clone());
        let over = gone.is_some() || session.engine.is_none();
        session.studio.collect_video(&mut ended, over);
        let done: Vec<_> = captures
            .extract_if(.., |(id, ..)| over || ended.contains_key(id))
            .collect();
        for (id, path, asked, _) in done {
            let result = match ended.remove(&id) {
                Some(result) => session.studio.picture(id, &path, result),
                None => Err(gone.clone().unwrap_or("the place was closed".into())),
            };
            let result = session.told(&asked, result);
            let sent = send(&asked, result);
            if port.is_none() {
                sent?;
            }
        }
        if let Some(how) = gone {
            let engine = session.engine.take();
            #[cfg(windows)]
            if engine.as_ref().is_some_and(|engine| engine.cut.is_some()) {
                session.adrift = engine.map(adrift::Adrift::new);
                continue;
            }
            if let Some(Listen { file, .. }) = port {
                note(file, engine.and_then(|e| e.rescued.clone()), Some(&how))?;
                return Err(how.into());
            }
        }
        if session.closed && port.is_some() {
            return Ok(());
        }
        #[cfg(windows)]
        session.drifts();
        // One connection's requests keep their order; another's need not wait for a capture.
        let free =
            |r: &listen::Request| r.is("finish") || captures.iter().all(|c| c.2.from != r.from);
        let next = waiting
            .iter()
            .position(free)
            .and_then(|i| waiting.remove(i));
        let idle = captures.is_empty() && !session.studio.recording();
        let turn = Duration::from_millis(if idle { 100 } else { 5 });
        let next = next.map_or_else(|| requests.recv_timeout(turn), Ok);
        let interrupted = INTERRUPTED.swap(false, Ordering::Relaxed);
        let request = match next {
            Ok(request) if !interrupted && free(&request) => request,
            Ok(request) if !interrupted => {
                waiting.push_back(request);
                continue;
            }
            Err(RecvTimeoutError::Disconnected) if captures.is_empty() => {
                #[cfg(windows)]
                session.settle(Instant::now() + Duration::from_secs(60), 0)?;
                return Ok(());
            }
            Err(RecvTimeoutError::Disconnected) => {
                std::thread::sleep(turn);
                continue;
            }
            Ok(_) | Err(RecvTimeoutError::Timeout) => {
                let Some(Listen { file, idle }) = port else {
                    if interrupted {
                        return Ok(());
                    }
                    continue;
                };
                #[cfg(windows)]
                if !interrupted && session.adrift.as_ref().is_some_and(|a| a.holds()) {
                    continue;
                }
                if interrupted || listen::idle(used, *idle) {
                    // A client can finish sending its batch and still be reading.
                    // Don't discard the save behind its draw. Probe once a second
                    // so an abandoned recording still ends on idle.
                    if !interrupted
                        && captures
                            .iter_mut()
                            .any(|(.., asked, last)| asked.listening(last))
                    {
                        continue;
                    }
                    if let Some(engine) = &mut session.engine {
                        let limit = Duration::from_secs(120);
                        if let Err(e) = engine.rescue(limit) {
                            if engine.abandon(limit) {
                                continue;
                            }
                            // Keep the only copy of the changes alive. Even --idle 0
                            // should give the caller time to reconnect or free space.
                            eprintln!("rodium: could not save on idle, will retry: {e}");
                            used = listen::awake() + Duration::from_secs(30).saturating_sub(*idle);
                            continue;
                        }
                        note(file, engine.rescued.take(), None)?;
                    }
                    return Ok(());
                }
                continue;
            }
        };
        if interrupts(&request) {
            let mut stops = listen::STOPS.lock().unwrap();
            let at = stops.iter().position(|s| s.0 == request.from);
            at.map(|at| stops.remove(at));
        }
        {
            let mut queue = listen::QUEUE.lock().unwrap();
            let at = queue.waiting.iter().position(|w| *w == request.from);
            at.map(|at| queue.waiting.swap_remove(at));
            let leaves = ["run", "wait", "input"].iter().any(|w| request.is(w));
            queue.at_work = leaves.then(|| (request.from, Instant::now()));
        }
        // A plugin can edit the place while the driver waits for a request.
        // Drain its reports before answering, without consuming command output.
        #[cfg(windows)]
        if port.is_some() && request.value["method"] == "status" {
            if let Some(engine) = &mut session.engine {
                engine.listen();
            }
            *pending.lock().unwrap() -= 1;
            status(request, &session.release);
            continue;
        }
        if let Some(engine) = &mut session.engine {
            let waits = ["play", "run", "wait", "input"];
            engine.asker = waits.iter().any(|w| request.is(w)).then_some(request.from);
        }
        let listen::Request {
            value,
            from,
            answer,
            form,
        } = request;
        let asked = Asked {
            camera: Default::default(),
            mcp: value["method"] == "tools/call",
            request: value,
            at: Instant::now(),
            from,
            answer,
            form,
        };
        session.agent |= asked.mcp;
        let result = match (asked.request.get("error"), asked.request.get("id")) {
            (Some(e), _) => Some(Err((-32700, e.to_string()))),
            // A notification wants no answer, and none of MCP's asks for anything here.
            (_, None) => continue,
            _ => session.answer(&asked),
        };
        if let Some(result) = result {
            let sent = send(&asked, result);
            // Report the deadline first. Finish closing the old process
            // before a new open can use the same Studio profile.
            #[cfg(target_os = "macos")]
            if let Some(mut engine) = session.expired_open.take() {
                engine.finish_startup();
            }
            if port.is_none() {
                sent?;
            }
        } else if let Some((id, path)) = session.begun.take() {
            captures.push((id, path, asked, Instant::now()));
        }
        used = listen::awake();
    }
}
