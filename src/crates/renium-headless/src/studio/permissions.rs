use super::{Asked, Tool};
use crate::Engine;
use serde_json::{Value, json};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

pub(super) fn extend(list: &mut Vec<Value>, tool: Tool) {
    let experience = json!({"type":"integer","minimum":1,"description":"Universe id of a different experience."});
    let mut get = tool(
        "get_permissions",
        "List Studio's permission keys, Open Cloud scopes, script capabilities, HTTP domains and upload directories. Select another experience with experience_id. With no place or id, read the user's defaults. Check requests_enabled and elicitation_supported before requesting changes.",
        json!({"experience_id":experience}),
        &[],
    );
    let permission = json!({"type":"string","description":"A key from get_permissions, or a bare Open Cloud scope."});
    let allowed =
        json!({"type":"boolean","description":"True to allow this permission, false to deny it."});
    let mut request = tool(
        "request_permission_change",
        "Ask the user to approve the narrowest changes to Studio permissions in one prompt. Changes are saved on approval and apply immediately. Pass permission with allowed, changes for several, or a full replacement http_domains list. Check get_permissions first. Keys marked always_allowed cannot be denied. If requests are disabled, ask the user to enable them in Studio under Start Page > Background agents > Permissions. Never repeat a request the user declined.",
        json!({
            "permission":permission, "allowed":allowed,
            "changes":{"type":"array","description":"Changes for one approval. Unchanged permissions are skipped.","items":{"type":"object","properties":{"permission":permission,"allowed":allowed},"required":["permission","allowed"]}},
            "experience_id":experience,
            "http_domains":{"type":"array","items":{"type":"string"},"description":"All allowed HTTP domains. An empty list clears them. Omit to keep them."},
            "reason":{"type":"string","description":"One sentence shown to the user."}
        }),
        &["reason"],
    );
    for (item, title, read) in [
        (&mut get, "Get Permissions", true),
        (&mut request, "Request Permission Change", false),
    ] {
        item["title"] = title.into();
        item["annotations"] = json!({"title":title,"readOnlyHint":read,"destructiveHint":false,"idempotentHint":true,"openWorldHint":true});
    }
    list.extend([get, request]);
}

pub(crate) fn error(code: &str, message: &str) -> String {
    json!({"error":code,"message":message}).to_string()
}

pub(crate) fn validate(a: &Value) -> Result<(), String> {
    let invalid = |message| error("INVALID_ARGUMENT", message);
    let valid = |change: &Value| {
        change["permission"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
            && change["allowed"].is_boolean()
    };
    if a["reason"].as_str().is_none_or(|s| s.trim().is_empty()) {
        return Err(invalid("reason must be a non-empty string"));
    }
    let one = a.get("permission").is_some() || a.get("allowed").is_some();
    let changes = a["changes"].as_array();
    if (one && !valid(a)) || changes.is_some_and(|v| !v.iter().all(valid)) {
        return Err(invalid(
            "Each permission needs a key and a boolean allowed value.",
        ));
    }
    if !one && changes.is_none_or(Vec::is_empty) && a.get("http_domains").is_none() {
        return Err(invalid(
            "Pass permission and allowed, changes, or http_domains.",
        ));
    }
    if let Some(domains) = a["http_domains"].as_array() {
        for domain in domains {
            let Some(name) = domain.as_str().map(|name| name.trim_matches(' ')) else {
                return Err(invalid("http_domains must be an array of strings"));
            };
            let host = name.strip_prefix("*.").unwrap_or(name);
            if name.len() > 253
                || (host != name && !host.contains('.'))
                || host.split('.').any(|part| {
                    part.is_empty()
                        || part.len() > 63
                        || part.starts_with('-')
                        || part.ends_with('-')
                        || !part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
                })
            {
                return Err(invalid(
                    "Invalid HTTP domain. Use a hostname such as example.com or *.example.com.",
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn change(
    engine: &mut Engine,
    mut work: Value,
    asked: &Asked,
    timeout: Duration,
) -> Result<Value, String> {
    let read = |engine: &mut Engine, work| {
        let reply = engine.studio_tool(work, timeout)?;
        if reply.get("error").is_some() {
            return Err(reply.to_string());
        }
        Ok(reply)
    };
    let proposal = read(engine, work.clone())?;
    let Some(prompt) = proposal["prompt"].as_str() else {
        return Ok(proposal);
    };
    let form = asked.form.as_ref().ok_or_else(|| error("ELICITATION_UNSUPPORTED",
        "This MCP client cannot show approval forms. Ask the user to change the permission in Studio."))?;
    let replies = form(prompt).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(600);
    loop {
        match replies.recv_timeout(Duration::from_secs(1)) {
            Ok(true) => break,
            Err(RecvTimeoutError::Timeout) if Instant::now() < deadline => {
                #[cfg(windows)]
                engine.listen();
            }
            _ => return Ok(json!({"text":"User declined."})),
        }
    }
    // Only the driver supplies this field, after a reply from the requesting
    // connection. Studio reads the current permissions again before saving.
    work["args"]["approved"] = prompt.into();
    read(engine, work)
}
