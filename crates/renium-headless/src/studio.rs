//! Studio's MCP vocabulary over the same editor and test as the original driver.
use crate::{Asked, Session, Told, engine, listen, whole};
use base64::{Engine as _, prelude::BASE64_STANDARD};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

mod play;

pub struct Studio {
    pub(super) id: String,
    images: Option<tempfile::TempDir>,
}

impl Studio {
    pub(super) fn new() -> std::io::Result<Self> {
        Ok(Self {
            id: listen::token()?,
            images: None,
        })
    }

    fn describe(&self, open: bool) -> Result<Value, String> {
        let mut info = json!({"id":self.id, "name":"Headless Studio", "mode":"Unavailable",
            "state":"Place is not open", "datamodel_types":[]});
        if open {
            let now = engine::status()?;
            let play = now["play"].as_str().unwrap_or("Starting");
            let (mode, sides): (_, &[_]) = match play {
                "Stopped" => ("Edit", &["Edit"]),
                "Running(Run)" => ("Play", &["Server"]),
                "Running(Solo)" => ("Play", &["Client", "Server"]),
                s if s.starts_with("Running(Server") => ("Play", &["Client", "Server", "Edit"]),
                _ => ("Play", &[]),
            };
            info["mode"] = mode.into();
            info["state"] = play.into();
            info["datamodel_types"] = json!(sides);
            info["persistedToCloud"] =
                (now["place"]["placeId"].is_u64() && now["place"]["version"].is_null()).into();
            if let Some(file) = now["place"].as_str() {
                info["file"] = file.into();
                info["name"] = Path::new(file)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(file)
                    .into();
            } else if let Some(id) = now["place"]["templateId"].as_u64() {
                info["name"] = format!("Template {id}").into();
            } else if let Some(place) = now["place"].as_object() {
                info["placeId"] = now["place"]["placeId"].clone();
                info["universeId"] = now["place"]["universeId"].clone();
                info["name"] = format!("Place {}", place["placeId"]).into();
            }
        }
        Ok(info)
    }

    fn store(&mut self, file: &str) -> Result<String, String> {
        let path = whole(file)?;
        if !matches!(
            Path::new(&path)
                .extension()
                .and_then(|s| s.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref(),
            Some("jpg" | "jpeg" | "png")
        ) {
            return Err("filePath must name a PNG or JPEG file".into());
        }
        let bytes = image_bytes(Path::new(&path))?;
        let id = format!("IMAGEID_{}", listen::token().map_err(|e| e.to_string())?);
        if self.images.is_none() {
            self.images = Some(tempfile::tempdir().map_err(|e| e.to_string())?);
        }
        fs::write(self.images.as_ref().unwrap().path().join(&id), bytes)
            .map_err(|e| e.to_string())?;
        Ok(id)
    }

    /// The caller can change or remove the original between storage and generation.
    pub fn stored_image(&self, uri: &str) -> Result<Value, String> {
        let folder = self
            .images
            .as_ref()
            .filter(|_| {
                uri.strip_prefix("IMAGEID_")
                    .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            })
            .ok_or("unknown image URI")?;
        let bytes = image_bytes(&folder.path().join(uri))?;
        let mime = if bytes[0] == 0xff {
            "image/jpeg"
        } else {
            "image/png"
        };
        Ok(json!({"type":"image","mimeType":mime,"data":BASE64_STANDARD.encode(bytes)}))
    }
}

fn image_bytes(file: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    const MAX: u64 = 5 * 1024 * 1024;
    fs::File::open(file)
        .and_then(|f| f.take(MAX + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX {
        return Err("image exceeds 5 MiB".into());
    }
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") && !bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Err("expected a PNG or JPEG image".into());
    }
    Ok(bytes)
}

// The original protocol uses single words and camelCase. Studio uses snake_case.
pub(super) fn named(name: &str) -> bool {
    name.contains('_') || matches!(name, "skill" | "subagent")
}

type Tool = fn(&str, &str, Value, &[&str]) -> Value;

pub(super) fn extend(list: &mut Vec<Value>, tool: Tool) {
    let string = json!({"type":"string"});
    let side = json!({"type":"string","enum":["Edit","Client","Server"]});
    let positive = json!({"type":"integer","minimum":1});
    list.extend([
        tool("list_roblox_studios", "List the Studio on this connection. Use its id as studio_id.", json!({}), &[]),
        tool("get_studio_state", "Get the open place, play state and available data models.", json!({}), &[]),
        tool("execute_luau", "Run Luau on the named data model and return values and output.", json!({
            "code":string, "datamodel_type":side, "timeout":{"type":"number","minimum":0,"maximum":900}
        }), &["code","datamodel_type"]),
        tool("start_stop_play", "Start a solo playtest or stop testing and return to Edit.",
            json!({"is_start":{"type":"boolean"}}), &["is_start"]),
        tool("get_console_output", "Read the most recent Studio output, including previous commands.", json!({}), &[]),
        tool("store_image", "Keep a local PNG or JPEG up to 5 MiB for generation. Returns an IMAGEID_ URI.",
            json!({"filePath":string}), &["filePath"]),
        tool("script_read", "Read a script by dot path with line numbers. For an inclusive range set should_read_entire_file to false.",
            json!({"target_file":string, "should_read_entire_file":{"type":"boolean"},
                "start_line_one_indexed":positive, "end_line_one_indexed_inclusive":positive, "datamodel_type":side}), &["target_file"]),
        tool("script_search", "Find up to ten scripts by part of a name. Separate keywords with spaces or commas.",
            json!({"keywords":string, "datamodel_type":side}), &["keywords"]),
        tool("script_grep", "Find up to fifty matching source lines with a Luau pattern.",
            json!({"query":string, "datamodel_type":side}), &["query"]),
        tool("multi_edit", "Apply literal edits in order to one script. To create one, supply className and an empty first old_string.",
            json!({"file_path":string, "datamodel_type":{"type":"string","enum":["Edit"]},
                "className":{"type":"string","enum":["Script","LocalScript","ModuleScript"]},
                "edits":{"type":"array","minItems":1,"items":{"type":"object","properties":{
                    "old_string":string,"new_string":string,"replace_all":{"type":"boolean"}},
                    "required":["old_string","new_string"]}}}), &["file_path","edits","datamodel_type"]),
        tool("search_game_tree", "Explore instances under a dot path. Filters use IsA and any name keyword. Default depth 3, at most 10.",
            json!({"path":string,"instance_type":string,"keywords":string,"max_depth":{"type":"integer"},
                "head_limit":positive,"datamodel_type":side}), &["datamodel_type"]),
        tool("inspect_instance", "Read properties, attributes and child counts for instances at a dot path.",
            json!({"path":string,"datamodel_type":side}), &["path","datamodel_type"]),
    ]);
    play::extend(list, tool);
    for item in list {
        let name = item["name"].as_str().unwrap();
        if named(name) && name != "list_roblox_studios" {
            let schema = &mut item["inputSchema"];
            schema["properties"]["studio_id"] =
                json!({"type":"string","description":"The id from list_roblox_studios."});
            schema["required"]
                .as_array_mut()
                .unwrap()
                .push("studio_id".into());
        }
    }
}

impl Session {
    /// Keep arguments inside JSON, including source with quotes and line breaks.
    fn studio_command(
        &mut self,
        name: &str,
        a: &Value,
        body: &str,
        asked: &Asked,
    ) -> Result<Value, String> {
        let args = Value::String(a.to_string());
        let prelude = include_str!("studio_path.luau");
        let code = format!(
            "local op, a = {name:?}, game:GetService('HttpService'):JSONDecode({args})\n{prelude}\n{body}"
        );
        let on = a["datamodel_type"]
            .as_str()
            .unwrap_or("Edit")
            .to_ascii_lowercase();
        let result = self.tool("run", &json!({"on":on,"code":code}), asked)?;
        let [value] = serde_json::from_str::<[Value; 1]>(result.values.unwrap().get())
            .map_err(|e| e.to_string())?;
        Ok(value)
    }

    pub(super) fn studio_call(
        &mut self,
        name: &str,
        args: &Value,
        asked: &Asked,
    ) -> Result<Told, String> {
        let mut clean;
        let a = if let Some(id) = args.get("studio_id") {
            if id != &self.studio.id {
                return Err("no such Studio here. Call list_roblox_studios again".into());
            }
            clean = args.clone();
            clean.as_object_mut().unwrap().remove("studio_id");
            &clean
        } else {
            args
        };
        Self::validate(name, a, &asked.request)?;
        let text = |key: &str| a[key].as_str().ok_or_else(|| format!("{key} is missing"));
        let about = match name {
            "list_roblox_studios" => {
                json!({"studios":[self.studio.describe(self.engine.is_some())?]})
            }
            "get_studio_state" => self.studio.describe(self.engine.is_some())?,
            "get_console_output" => json!({"text":self.engine()?.output.console()}),
            "start_stop_play" => {
                if a["team_test"] == true || a.get("team_test_session_id").is_some() {
                    return Err("Team Test is not available here".into());
                }
                let start = a["is_start"].as_bool().ok_or("is_start is missing")?;
                return self.tool(if start { "play" } else { "stop" }, &json!({}), asked);
            }
            "execute_luau" => {
                let on = text("datamodel_type")?.to_ascii_lowercase();
                let timeout = a["timeout"].as_f64().unwrap_or(300.);
                return self.tool(
                    "run",
                    &json!({"code":text("code")?, "on":on, "timeout":timeout}),
                    asked,
                );
            }
            "store_image" => json!({"text":self.studio.store(text("filePath")?)?}),
            "user_keyboard_input" | "user_mouse_input" => {
                return self.tool("input", &play::input(name, a)?, asked);
            }
            "character_navigation" => {
                let mut a = a.clone();
                a["datamodel_type"] = "Client".into();
                let position =
                    self.studio_command(name, &a, include_str!("studio/walk.luau"), asked)?;
                json!({"position":position})
            }
            "script_read" | "script_search" | "script_grep" | "multi_edit" | "search_game_tree"
            | "inspect_instance" => {
                let result =
                    self.studio_command(name, a, include_str!("studio_query.luau"), asked)?;
                let text = match result {
                    Value::String(s) => s,
                    other => other.to_string(),
                };
                json!({"text":text})
            }
            _ => return self.tool(name, a, asked),
        };
        Ok(about.into())
    }
}
