//! Declarative parts of CollectionDebugger.rbxm and of the Foundation style
//! rules it ships. No plugin code is bundled.
use super::*;
use serde_json::{Map, Value as Json, json};
use std::collections::BTreeSet;

const RULES: &str = "/Foundation/Foundation/Generated/StyleRules/";

/// Foundation generates one tag per design token, so a token the plugin reads
/// directly (`tokens.Color.Content.Emphasis`, `Color.System.Success`,
/// `Color.Shift.Shift_200`, `Size.Size_400`, ...) has the value of its tag.
const TOKEN_TAGS: [&str; 15] = [
    "content-emphasis",
    "content-default",
    "text-color-defaults",
    "content-muted",
    "bg-system-success",
    "bg-system-warning",
    "bg-system-alert",
    "bg-action-standard",
    "content-action-standard",
    "bg-shift-200",
    "stroke-system-emphasis",
    "size-400-400",
    "size-500-500",
    "stroke-standard",
    "padding-small",
];

/// Colors as [r, g, b], UDim as its offset, UDim2 as [xs, xo, ys, yo].
fn value(v: &V) -> Json {
    match v {
        V::Num(n) => json!(n),
        V::Bool(b) => json!(b),
        V::Str(s) | V::Path(s) => json!(&**s),
        V::Call(f, a) if f.ends_with("UDim.new") => value(a.get(1).unwrap_or(&V::Nil)),
        V::Call(_, a) => a.iter().map(value).collect(),
        _ => Json::Null,
    }
}

/// Resolve `$Attribute` references and prefix pseudo-instance properties,
/// e.g. `UIPadding.PaddingLeft`.
fn flatten(rule: &rbx::Tab, attrs: &mut HashMap<String, Json>, out: &mut Map<String, Json>) {
    for a in items(rule.get("attributes")).iter().filter_map(table) {
        let a = a.borrow();
        if let (Some(name), Some(v)) = (text(&a, "name"), a.get("value")) {
            attrs.insert(name, value(v));
        }
    }
    let prefix = text(rule, "pseudo").map_or_else(String::new, |p| p + ".");
    if let Some(props) = rule.get("properties").and_then(table) {
        for (k, v) in &props.borrow().fields {
            let v = match v {
                V::Str(s) if s.starts_with('$') => attrs.get(&s[1..]).cloned().unwrap_or_default(),
                v => value(v),
            };
            out.insert(format!("{prefix}{k}"), v);
        }
    }
    for child in items(rule.get("children")).iter().filter_map(table) {
        flatten(&child.borrow(), attrs, out);
    }
}

pub(super) fn extract(scripts: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>> {
    let labels = plugin_labels(scripts, "CollectionDebugger")?;
    let style = table(&module(scripts, "/Host/Components/constants")?.eval())
        .context("CollectionDebugger constants")?;
    let metrics: BTreeMap<_, _> = style
        .borrow()
        .fields
        .iter()
        .filter_map(|(k, v)| match v {
            V::Num(n) => Some((k.to_string(), *n)),
            _ => None,
        })
        .collect();
    // Tags the plugin and the Foundation components it renders name.
    let mut wanted: BTreeSet<String> = TOKEN_TAGS.iter().map(|t| t.to_string()).collect();
    // Localization tables sit among the modules as JSON.
    for (path, bytecode) in scripts {
        if (path.starts_with("CollectionDebugger/Src/")
            || ["Badge", "TextInput", "InputField"]
                .iter()
                .any(|c| path.contains(&format!("/Foundation/Components/{c}/"))))
            && let Ok(chunk) = rbx::load(bytecode)
        {
            for s in chunk.strings() {
                wanted.extend(s.split_whitespace().map(str::to_owned));
            }
        }
    }
    let mut tags = Map::new();
    for theme in THEMES {
        let mut out = Map::new();
        let files = [
            "CommonAttribute".to_owned(),
            "DesktopAttribute".to_owned(),
            "Typography/BuilderSans/DesktopAttribute".to_owned(),
            format!("Default/{theme}Attribute"),
        ];
        for file in files {
            let rules = table(&module(scripts, &format!("{RULES}{file}"))?.eval())
                .with_context(|| format!("Foundation {file}"))?;
            for (tag, rule) in &rules.borrow().fields {
                if let (true, Some(rule)) = (wanted.contains(&**tag), table(rule)) {
                    let mut props = Map::new();
                    flatten(&rule.borrow(), &mut HashMap::new(), &mut props);
                    out.insert(tag.to_string(), props.into());
                }
            }
        }
        ensure!(
            TOKEN_TAGS.iter().all(|t| out.contains_key(*t)),
            "Foundation token tags"
        );
        tags.insert(theme.into(), out.into());
    }
    Ok(serde_json::to_vec(
        &json!({"labels": labels, "metrics": metrics, "tags": tags}),
    )?)
}
