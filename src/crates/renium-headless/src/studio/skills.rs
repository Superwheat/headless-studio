use super::{Asked, Session, Tool};
use crate::installed;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) fn extend(list: &mut Vec<Value>, tool: Tool) {
    let name = json!({"type":"string","description":"Unique personal skill name using lowercase letters, digits, underscores and dashes. The rbx- prefix is reserved."});
    let description = json!({"type":"string","description":"One line describing in third person when to use the skill."});
    let body =
        json!({"type":"string","description":"Complete Markdown instructions for the skill."});
    let mut create = tool(
        "create_skill",
        "Create a personal skill and publish it to the signed-in user's Assistant.",
        json!({"skill_name":name, "skill_description":description, "skill_body":body}),
        &["skill_name", "skill_description", "skill_body"],
    );
    let mut edit = tool(
        "edit_skill",
        "Update the name, description or body of an existing personal skill. Omitted fields keep their current values.",
        json!({"skill_name":{"type":"string","description":"Current skill name."},
            "new_name":name, "new_description":description, "new_skill_body":body}),
        &["skill_name"],
    );
    for (item, title, destructive) in [
        (&mut create, "Create Skill", false),
        (&mut edit, "Edit Skill", true),
    ] {
        item["title"] = title.into();
        item["annotations"] = json!({"title":title,"readOnlyHint":false,"destructiveHint":destructive,"idempotentHint":false,"openWorldHint":false});
    }
    list.extend([create, edit]);
    let names = guides().into_keys().collect::<Vec<_>>().join(", ");
    for name in ["skill", "get_roblox_skill"] {
        let mut get = tool(
            name,
            "Load a step-by-step Roblox or personal guide before taking action. Follow its procedures and scripts. Call list_roblox_skills to find more guides.",
            json!({"skill_name":{"type":"string","description":format!("Skill to load. Options include {names}")}}),
            &["skill_name"],
        );
        get["title"] = "Skill".into();
        get["annotations"] = json!({"title":"Skill","readOnlyHint":true,"destructiveHint":false,"idempotentHint":false,"openWorldHint":false});
        get["_meta"] = json!({"anthropic/alwaysLoad":true});
        list.push(get);
    }
    for name in ["list_skills", "list_roblox_skills"] {
        let mut index = tool(
            name,
            "List every available skill with its source and when to use it. Load matching skills with get_roblox_skill before answering a Roblox question or starting work.",
            json!({}),
            &[],
        );
        index["title"] = "List Skills".into();
        index["annotations"] = json!({"title":"List Skills","readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false});
        index["_meta"] = json!({"anthropic/alwaysLoad":true});
        list.push(index);
    }
}

// Older bundles have no copy of Assistant's documents.
fn guides() -> BTreeMap<&'static str, &'static str> {
    include_str!("guides.md")
        .split("## ")
        .skip(1)
        .filter_map(|s| s.split_once('\n'))
        .map(|(name, body)| (name.trim(), body.trim()))
        .collect()
}

fn document(text: &str) -> Option<(String, &str, &str)> {
    let (header, body) = text.strip_prefix("---\n")?.split_once("\n---\n")?;
    let field = |key| {
        header
            .lines()
            .find_map(|s| s.strip_prefix(key))
            .map(str::trim)
    };
    if field("enabled:") == Some("false") || body.trim().is_empty() {
        return None;
    }
    let name = field("name:")?;
    let name = name.strip_prefix("rbx-").unwrap_or(name);
    Some((format!("rbx-{name}"), field("description:")?, body))
}

fn expand(mut body: String) -> String {
    if body.contains("{ToolNames.") {
        for (token, tool) in [
            ("CreateSkill", "create_skill"),
            ("EditSkill", "edit_skill"),
            ("QuestionAnswer", "ask_questions"),
            ("ExecuteLuau", "execute_luau"),
            ("GetConsoleOutput", "get_console_output"),
            ("GameTree", "search_game_tree"),
            ("FileSearch", "script_search"),
            ("GrepSearch", "script_grep"),
            ("InspectInstance", "inspect_instance"),
            ("ReadFile", "script_read"),
            ("MultiEdit", "multi_edit"),
            ("ScreenCapture", "screen_capture"),
            ("StartStopPlay", "start_stop_play"),
        ] {
            body = body.replace(&format!("{{ToolNames.{token}}}"), tool);
        }
    }
    body
}

impl Session {
    pub(super) fn write_skill(
        &mut self,
        tool: &str,
        a: &Value,
        asked: &Asked,
    ) -> Result<Value, String> {
        let current = a["skill_name"].as_str().unwrap_or_default();
        if current.trim().is_empty() {
            return Err("skill_name is required".into());
        }
        let edit = tool == "edit_skill";
        let fields = if edit {
            ["new_name", "new_description", "new_skill_body"]
        } else {
            ["skill_name", "skill_description", "skill_body"]
        };
        let [name, description, body] = fields.map(|k| a[k].as_str());
        if edit && name.or(description).or(body).is_none() {
            return Err("Supply new_name, new_description or new_skill_body".into());
        }
        if current.starts_with("rbx-") || name.is_some_and(|s| s.starts_with("rbx-")) {
            return Err("The rbx- prefix is reserved for read-only Roblox skills".into());
        }
        for key in fields {
            if (!edit || a.get(key).is_some())
                && a[key].as_str().is_none_or(|s| s.trim().is_empty())
            {
                return Err(format!("{key} cannot be empty"));
            }
        }
        if name.is_some_and(|s| {
            !s.bytes()
                .all(|c| matches!(c,b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
        }) {
            return Err(
                "Skill names take lowercase letters, digits, underscores and dashes".into(),
            );
        }
        if description.is_some_and(|s| s.contains(['\n', '\r'])) {
            return Err("The description must be a single line".into());
        }
        self.studio.skills = None;
        Ok(self.tool(tool, a, asked)?.about)
    }

    fn manuals(&self) -> Option<BTreeMap<String, String>> {
        let bundle = self
            .bundle
            .clone()
            .map_or_else(installed::bundle, Ok)
            .ok()?;
        #[cfg(target_os = "macos")]
        let bundle = installed::copy(&bundle).folder;
        let file = std::fs::read(bundle.join("studio-skills.json")).ok()?;
        serde_json::from_slice(&file).ok()
    }

    pub(super) fn skills(&mut self, name: Option<&str>, asked: &Asked) -> Result<Value, String> {
        // Keep only the account's index. Opening a guide never pins the rest of the manuals.
        if self.studio.skills.is_none() || (name.is_none() && self.engine.is_some()) {
            let info = self.tool("list_skills", &json!({}), asked)?;
            self.studio.skills = Some(info.about);
        }
        let profile = self.studio.skills.as_ref().unwrap();
        let fallback = guides();
        let manuals = self.manuals().unwrap_or_default();
        let mut available = BTreeMap::new();
        let contains = |key: &str, name: &str| {
            profile[key]
                .as_array()
                .is_some_and(|names| names.iter().any(|n| n == name))
        };
        let folders = profile["folders"].as_str().unwrap_or_default();
        for (folder, text) in &manuals {
            let Some((id, description, body)) = document(text) else {
                continue;
            };
            let allowed = folders.split(',').find_map(|s| {
                let (key, value) = s.split_once(':').unwrap_or((s, "true"));
                (key.trim() == folder).then(|| value.trim().eq_ignore_ascii_case("true"))
            });
            if !contains("disabled", &id)
                && (allowed.unwrap_or_else(|| fallback.contains_key(id.as_str()))
                    || contains("enabled", &id))
            {
                available.insert(id, ("Roblox", description, Some(body)));
            }
        }
        if manuals.is_empty() {
            for (id, body) in fallback {
                let desc = body.lines().next().unwrap_or(id);
                available.insert(id.into(), ("Headless Studio", desc, Some(body)));
            }
        }
        if let Some(assets) = profile["assets"].as_object() {
            for (id, asset) in assets {
                if asset["isDisabled"] != true {
                    let description = asset["description"].as_str().unwrap_or_default();
                    available.insert(id.clone(), ("Local", description, None));
                }
            }
        }
        if let Some(name) = name {
            let body = match available.get(name) {
                Some((_, _, Some(body))) => body.to_string(),
                Some(_) => self
                    .tool("skill", &json!({"skill_name":name}), asked)?
                    .about["text"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                None if contains("disabled", name)
                    || profile["assets"][name]["isDisabled"] == true =>
                {
                    return Err(format!(
                        "Skill \"{name}\" is turned off. Enable it in Assistant settings under Skills."
                    ));
                }
                None => {
                    return Err(format!(
                        "Unknown skill: \"{name}\". Available skills: {}",
                        available.keys().cloned().collect::<Vec<_>>().join(", ")
                    ));
                }
            };
            return Ok(json!({"text":expand(body),"structuredContent":{"skillName":name}}));
        }
        let mut text = String::from("<available_skills>\n");
        for (name, (source, description, _)) in available {
            text += &format!(
                "  <skill>\n    <name>{name}</name>\n    <source>{source}</source>\n    <description>{description}</description>\n  </skill>\n"
            );
        }
        text += "</available_skills>\n\nTo use a skill, call get_roblox_skill with its name before writing code or taking action, and follow the returned guidance.";
        Ok(json!({"text":text}))
    }
}
