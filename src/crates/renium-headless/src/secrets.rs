//! Studio keeps a value and a domain for each local secret. Only names and domains come back.
use crate::Engine;
use base64::{Engine as _, prelude::BASE64_STANDARD};
use renium_ipc::{LocalSecret, PlaceSecurity};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

pub const IN_TEST: &str = "a test keeps the secrets it began with. Stop it first";

impl Engine {
    pub fn secrets(&mut self, args: &Value, timeout: Duration) -> Result<Value, String> {
        let until = Instant::now() + timeout;
        let mut rows = self.local_secrets(PlaceSecurity::StudioSecretsRead, until)?;
        if let Some(op) = change(&rows, &args["set"], &args["remove"])? {
            rows = self.local_secrets(op, until)?;
        }
        let names: Vec<_> = rows
            .into_iter()
            .map(|[name, domain]| json!({"name":name, "domain":domain}))
            .collect();
        Ok(json!({"secrets":names}))
    }
}

fn text<'a>(v: &'a Value, what: &str, longest: usize) -> Result<Option<&'a str>, String> {
    match v {
        Value::Null => Ok(None),
        Value::String(text) if text.len() <= longest => Ok(Some(text)),
        Value::String(_) => Err(format!("{what} is longer than {longest} bytes")),
        _ => Err(format!("{what} is not text")),
    }
}

/// Like Studio's settings window, save all rows at once and supply only new values.
fn change(
    there: &[[String; 2]],
    set: &Value,
    remove: &Value,
) -> Result<Option<PlaceSecurity>, String> {
    let empty = |v: &Value| v.as_array().is_none_or(Vec::is_empty);
    if empty(set) && empty(remove) {
        return Ok(None);
    }
    let mut rows: BTreeMap<_, _> = there
        .iter()
        .map(|[name, domain]| {
            (
                name.as_str(),
                LocalSecret {
                    original: Some(name.clone()),
                    name: name.clone(),
                    domain: domain.clone(),
                    replacement: None,
                },
            )
        })
        .collect();
    let mut removed = Vec::new();
    let mut seen = HashSet::new();
    for one in remove.as_array().into_iter().flatten() {
        let name = one.as_str().ok_or("remove takes names")?;
        if rows.remove(name).is_none() {
            return Err(format!("there is no secret {name:?}"));
        }
        seen.insert(name);
        removed.push(name.into());
    }
    for one in set.as_array().into_iter().flatten() {
        if !one.as_object().is_some_and(|o| {
            o.keys()
                .all(|k| matches!(k.as_str(), "name" | "value" | "domain"))
        }) {
            return Err("each secret to set has a name, a value and a domain".into());
        }
        let name = text(&one["name"], "the name of a secret", 256)?
            .filter(|name| !name.is_empty())
            .ok_or("a secret has no name")?;
        if !seen.insert(name) {
            return Err(format!("{name:?} is there twice"));
        }
        let value =
            text(&one["value"], "the value of a secret", 1024)?.map(|v| BASE64_STANDARD.encode(v));
        let domain = text(&one["domain"], "the domain of a secret", 1024)?;
        if domain == Some("") {
            return Err(format!("the domain of {name:?} is empty"));
        }
        if let Some(row) = rows.get_mut(name) {
            row.replacement = value;
            if let Some(domain) = domain {
                row.domain = domain.into();
            }
        } else {
            rows.insert(
                name,
                LocalSecret {
                    original: None,
                    name: name.into(),
                    replacement: Some(value.ok_or_else(|| format!("{name:?} has no value"))?),
                    domain: domain
                        .ok_or_else(|| format!("{name:?} has no domain"))?
                        .into(),
                },
            );
        }
    }
    Ok(Some(PlaceSecurity::StudioSecretsWrite {
        rows: rows.into_values().collect(),
        removed,
    }))
}

#[test]
fn changes() {
    let there = [["old", "a.com"], ["kept", "*"]].map(|t| t.map(str::to_owned));
    let apply = |set, remove| change(&there, &set, &remove);
    assert_eq!(apply(Value::Null, json!([])), Ok(None));
    let row = |original: Option<&str>, name: &str, domain: &str, value: Option<&str>| LocalSecret {
        original: original.map(str::to_owned),
        name: name.into(),
        domain: domain.into(),
        replacement: value.map(str::to_owned),
    };
    let set = json!([{ "name": "kept", "value": "1" }, { "name": "new", "value": "", "domain": "*.b.com" }]);
    assert_eq!(
        apply(set, json!(["old"])),
        Ok(Some(PlaceSecurity::StudioSecretsWrite {
            rows: vec![
                row(Some("kept"), "kept", "*", Some("MQ==")),
                row(None, "new", "*.b.com", Some("")),
            ],
            removed: vec!["old".into()],
        }))
    );
    let set = json!([{ "name": "old", "domain": "b.com" }]);
    let Ok(Some(PlaceSecurity::StudioSecretsWrite { rows, .. })) = apply(set, Value::Null) else {
        panic!("a new domain alone");
    };
    assert_eq!(rows[1], row(Some("old"), "old", "b.com", None));
    for (set, remove) in [
        (json!([{ "name": "" }]), json!([])),
        (json!([{ "name": "new", "domain": "*" }]), json!([])),
        (json!([{ "name": "new", "value": "1" }]), json!([])),
        (json!([{ "name": "old", "domain": "" }]), json!([])),
        (json!([{ "name": "old", "value": 1 }]), json!([])),
        (json!([{ "name": "old", "secret": "1" }]), json!([])),
        (json!([{ "name": "old" }]), json!(["old"])),
        (json!([]), json!(["none"])),
    ] {
        assert!(apply(set, remove).is_err());
    }
}
