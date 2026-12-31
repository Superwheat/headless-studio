//! StyleEditor/Src/Util/TokenHelpers and property token references.
use super::*;
use serde_json::{Value as Json, json};

fn property(s: S, key: &str, value: c_int) -> Json {
    // Resolved properties and inherited attributes use the same editable
    // representation as local values, including fonts and sequences.
    let base = s.top();
    s.global(c"typeof");
    s.dup(value);
    unsafe { (api().call)(s.0, 1, 1) };
    let handlers = s.field(REGISTRY, c"renium.lua");
    s.field(handlers, c"_formatProperty");
    s.dup(base + 1);
    s.dup(value);
    unsafe { (api().call)(s.0, 2, 1) };
    let row = json!({"key":key,"kind":s.text(base+1),"value":s.text(-1)});
    s.truncate(base);
    row
}

fn attributes(s: S, sheet: c_int, tokens: &mut serde_json::Map<String, Json>) {
    let name = s.text(s.field(sheet, c"Name")).unwrap_or_default();
    let attrs = s.method(sheet, c"GetAttributes", 1, |_| 0);
    unsafe { (api().pushnil)(s.0) };
    while unsafe { (api().next)(s.0, attrs) } != 0 {
        if let Some(key) = s.text(-2) {
            let mut prop = property(s, &key, s.top());
            prop["source"] = json!(name);
            tokens.insert(key, prop);
        }
        s.pop(1);
    }
}

// TokenHelpers.getTokenSourceStyleSheet searches the chain in reverse.
fn source_sheet(s: S, chain: c_int, token: &str) -> Option<u64> {
    let name = token.trim().strip_prefix('$')?;
    if !name
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return None;
    }
    for i in (1..=unsafe { (api().objlen)(s.0, chain) }).rev() {
        unsafe { (api().rawgeti)(s.0, chain, i) };
        let target = s.top();
        let attr = s.method(target, c"GetAttribute", 1, |s| {
            s.str(name);
            1
        });
        if s.kind(attr) != T_NIL {
            return known(s, target);
        }
        s.pop(2);
    }
    None
}

fn rule_links(s: S, rule: c_int, values: &mut Vec<Json>, transitions: bool) {
    // The base snapshot serializes concrete TweenInfo only. Token references
    // share the transition field, distinct from a property of the same name.
    if transitions {
        let table = s.method(rule, c"GetPropertyTransitions", 1, |_| 0);
        unsafe { (api().pushnil)(s.0) };
        while unsafe { (api().next)(s.0, table) } != 0 {
            if let (Some(key), Some(value)) = (s.text(-2), s.text(-1)) {
                values.push(json!({"key":key,"kind":"TweenInfo","value":value}));
            }
            s.pop(1);
        }
    }
    let mut links = values
        .iter_mut()
        .filter(|v| {
            v["kind"] == "string"
                && v["value"]
                    .as_str()
                    .is_some_and(|s| s.trim_start().starts_with('$'))
        })
        .peekable();
    if links.peek().is_none() {
        return;
    }
    let service = s.service(c"StylingService");
    let info = s.method(service, c"GetStyleInfo", 1, |s| {
        s.dup(rule);
        1
    });
    let props = s.field(info, c"Properties");
    let sheet = s.method(rule, c"FindFirstAncestorWhichIsA", 1, |s| {
        s.str("StyleSheet");
        1
    });
    let chain = (s.kind(sheet) != T_NIL).then(|| {
        s.method(service, c"GetStyleSheetDerivesChain", 1, |s| {
            s.dup(sheet);
            1
        })
    });
    let base = s.top();
    for row in links {
        let key = row["key"].as_str().unwrap();
        let prop = with_cstr(key, |name| s.field(props, name));
        if s.kind(prop) == T_TABLE {
            let value = s.field(prop, c"Value");
            let error = s.field(prop, c"Error");
            let fallback = unsafe { (api().toboolean)(s.0, error) } != 0
                || s.text(value).as_deref() == Some("$");
            let resolved = (!fallback).then(|| property(s, key, value));
            let sheet = chain.and_then(|c| source_sheet(s, c, row["value"].as_str()?));
            row["link"] = json!({"resolved":resolved, "sheet":sheet});
        }
        s.truncate(base);
    }
}

pub(super) fn inherited_tokens(l: L, data: &mut String) {
    if !data.contains('$') && !data.contains("StyleEditorSupportTransitions2") {
        return;
    }
    let Ok(mut snapshot) = serde_json::from_str::<Json>(data) else {
        return;
    };
    let Some(id) = snapshot["selected"].as_u64() else {
        return;
    };
    let Some(node) = snapshot["nodes"]
        .as_array()
        .and_then(|nodes| nodes.iter().find(|n| n["id"] == id))
    else {
        return;
    };
    if node["class"] == "StyleRule" {
        let probes = &snapshot["probes"];
        let transitions = probes["StyleEditorSupportTransitions2"] == true
            && probes["GetEngineFeature/StylingTransitions"] == true;
        if let Some(values) = snapshot["values"].as_array_mut() {
            let result = run(l, |t| {
                let s = S(t);
                let objs = s.field(REGISTRY, c"renium.objs");
                rule_links(s, instance_with(s, objs, id), values, transitions);
            });
            if result.is_ok() {
                *data = snapshot.to_string();
            }
        }
        return;
    }
    if node["class"] != "StyleSheet" || node["derives"].as_array().is_none_or(Vec::is_empty) {
        return;
    }
    let mut tokens = serde_json::Map::new();
    // Let StylingService order the chain, including diamonds. As in the
    // plugin's pcall, a failed lookup must not publish a partial chain.
    let result = run(l, |t| {
        let s = S(t);
        let objs = s.field(REGISTRY, c"renium.objs");
        let sheet = instance_with(s, objs, id);
        let service = s.service(c"StylingService");
        let chain = s.method(service, c"GetStyleSheetDerivesChain", 1, |s| {
            s.dup(sheet);
            1
        });
        for i in 1..=unsafe { (api().objlen)(t, chain) } {
            unsafe { (api().rawgeti)(t, chain, i) };
            let target = s.top();
            if known(s, target) != Some(id) {
                attributes(s, target, &mut tokens);
            }
            s.truncate(chain);
        }
    });
    if result.is_ok() {
        snapshot["inherited"] = Json::Object(tokens);
        *data = snapshot.to_string();
    }
}
