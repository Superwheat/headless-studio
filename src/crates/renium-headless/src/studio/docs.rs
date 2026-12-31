use super::Tool;
use serde_json::{Value, json};

pub(super) fn extend(list: &mut Vec<Value>, tool: Tool) {
    let string = json!({"type":"string"});
    let mut practices = tool(
        "get_best_practices",
        "Check Roblox's current APIs, replacements and guidance before planning systems or editing Luau. Never use deprecated features. Without filters, returns all features or an index. Then load relevant skills with get_roblox_skill or read the guide with http_get.",
        json!({"query":{"type":"string","description":"Match any word in feature names, ids, areas, APIs, replacements, summaries or guidance. More matching words rank first."},
               "area":{"type":"string","description":"Exact feature area, for example input or networking."}}),
        &[],
    );
    practices["title"] = "Best Practices".into();
    practices["annotations"] = json!({"title":"Best Practices","readOnlyHint":true,
        "destructiveHint":false,"idempotentHint":true,"openWorldHint":true});
    practices["_meta"] = json!({"anthropic/alwaysLoad":true});
    list.push(practices);
    super::skills::extend(list, tool);
    list.push(tool("submit_feedback","Send an explicit Studio or MCP issue to Roblox. Leave out personal data, code and credentials. At most 4,000 bytes.",
        json!({"feedback":string}),&["feedback"]));
    list.push(tool("http_get","Read a .md file or llms.txt under https://create.roblox.com/docs/ or https://github.com/Roblox/libmp/. A query returns matching lines with context.",
        json!({"url":{"type":"string"},"query":{"type":"string"},"context_lines":{"type":"integer","minimum":0},"return_full":{"type":"boolean"}}),&["url"]));
}

pub(super) fn get(url: &str, a: &Value) -> Result<String, String> {
    let path = url
        .strip_prefix("https://create.roblox.com/docs/")
        .or_else(|| url.strip_prefix("https://github.com/Roblox/libmp/"))
        .ok_or("Expected a Roblox Creator documentation or LibMP URL")?;
    if !(path.ends_with(".md") || path.rsplit('/').next() == Some("llms.txt"))
        || path.split('/').any(|p| matches!(p, ".." | "." | ""))
        || path.contains(['?', '#', '%', '\\'])
        || path.chars().any(char::is_control)
    {
        return Err("Supply a documentation path ending in .md or llms.txt".into());
    }
    let raw = url
        .strip_prefix("https://github.com/Roblox/libmp/blob/")
        .map(|p| format!("https://raw.githubusercontent.com/Roblox/libmp/{p}"));
    let doc = renium_fetch::text(raw.as_deref().unwrap_or(url)).map_err(|e| e.to_string())?;
    let query = a["query"].as_str().unwrap_or("").trim().to_lowercase();
    if query.is_empty() {
        return Ok(doc);
    }
    let around = a["context_lines"].as_u64().unwrap_or(3) as usize;
    let mut found = String::new();
    let lines: Vec<_> = doc.lines().collect();
    for exact in [true, false] {
        let mut next = 0;
        for (i, line) in lines.iter().enumerate() {
            let lower = line.to_lowercase();
            let matches = if exact {
                lower.contains(&query)
            } else {
                query.split_whitespace().any(|word| lower.contains(word))
            };
            if !matches {
                continue;
            }
            if a["return_full"] == true {
                return Ok(doc);
            }
            let from = i.saturating_sub(around).max(next);
            if next != 0 && from > next {
                found.push_str("...\n");
            }
            next = i.saturating_add(1).saturating_add(around).min(lines.len());
            for l in &lines[from..next] {
                found.push_str(l);
                found.push('\n');
            }
        }
        if !found.is_empty() {
            return Ok(found);
        }
        if !query.contains(char::is_whitespace) {
            break;
        }
    }
    Ok(format!("No matches for {query}"))
}
