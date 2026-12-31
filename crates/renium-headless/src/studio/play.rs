use super::Tool;
use serde_json::{Value, json};

pub(super) fn extend(list: &mut Vec<Value>, tool: Tool) {
    let number = json!({"type":"number"});
    let string = json!({"type":"string"});
    let client = json!({"type":"string","enum":["Client"]});
    let actions = |mut fields: Value| {
        fields["instance_path"] = string.clone();
        fields["wait_time_ms"] = json!({"type":"number","minimum":0,"maximum":10000});
        json!({"datamodel_type":{"type":"string","enum":["Client","Edit"]},
            "plugin_gui_id":string,
            "actions":{"type":"array","minItems":1,"items":{"type":"object","properties":fields,"required":["action"]}}})
    };
    list.extend([
        tool("user_keyboard_input", "Send keys or text in order. An instance_path clicks the target first. Waits are in milliseconds.",
            actions(json!({"action":{"type":"string","enum":["keyDown","keyUp","keyPress","textInput","wait"]},
                "key_code":string,"text_inputs":string})), &["actions","datamodel_type"]),
        tool("user_mouse_input", "Move, click or scroll in order. Use x and y, instance_path or the previous position.",
            actions(json!({"action":{"type":"string","enum":["moveTo","mouseButtonDown","mouseButtonUp","mouseButtonClick","scrollUp","scrollDown","wait"]},
                "x":number,"y":number,"mouse_button":{"type":"string","enum":["left","right"]}})), &["actions","datamodel_type"]),
        tool("character_navigation","Walk the local player to an instance or x, y, z using pathfinding.",
            json!({"datamodel_type":client,"instance_path":string,"x":number,"y":number,"z":number,
                "speed_multiplier":{"type":"number","minimum":0.1,"maximum":10}}), &["datamodel_type"]),
    ]);
}

pub(super) fn input(name: &str, a: &Value) -> Result<Value, String> {
    let keyboard = name == "user_keyboard_input";
    let mut events = Vec::new();
    for step in a["actions"]
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or("actions is empty")?
    {
        let action = step["action"].as_str().ok_or("an action is missing")?;
        if action == "wait" {
            let time = step["wait_time_ms"]
                .as_f64()
                .filter(|t| (0.0..=10000.).contains(t))
                .ok_or("wait_time_ms must be between 0 and 10000")?;
            events.push(json!({"wait":time / 1000.}));
            continue;
        }
        let target = step.get("instance_path");
        let mut event = if keyboard {
            if let Some(path) = target {
                events.push(json!({"mouse":"left","instance_path":path}));
            }
            match action {
                "textInput" => json!({"text":step["text_inputs"]}),
                "keyDown" | "keyUp" | "keyPress" => json!({"key":step["key_code"]}),
                _ => return Err(format!("unknown keyboard action {action}")),
            }
        } else {
            let mut mouse = match action {
                "moveTo" => json!({"state":"move"}),
                "scrollUp" => json!({"wheel":1}),
                "scrollDown" => json!({"wheel":-1}),
                "mouseButtonDown" | "mouseButtonUp" | "mouseButtonClick" => {
                    json!({"mouse":step["mouse_button"]})
                }
                _ => return Err(format!("unknown mouse action {action}")),
            };
            if let Some(path) = target {
                mouse["instance_path"] = path.clone();
            } else if step.get("x").is_some() || step.get("y").is_some() {
                mouse["at"] = json!([step["x"], step["y"]]);
            }
            mouse
        };
        match action {
            "keyDown" | "mouseButtonDown" => event["state"] = "down".into(),
            "keyUp" | "mouseButtonUp" => event["state"] = "up".into(),
            _ => {}
        }
        events.push(event);
    }
    let on = a["datamodel_type"]
        .as_str()
        .unwrap_or("Client")
        .to_ascii_lowercase();
    Ok(json!({"events":events,"on":on,"panel":a["plugin_gui_id"]}))
}
