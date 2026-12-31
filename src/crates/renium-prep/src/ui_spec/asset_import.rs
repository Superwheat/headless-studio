//! Recover the importer's resources and property order before stripping its package.
use super::*;

#[derive(Serialize)]
pub(super) struct Spec {
    strings: BTreeMap<String, String>,
    widths: Vec<f64>,
    sections: BTreeMap<String, Vec<Section>>,
}

#[derive(Serialize)]
struct Section {
    name: String,
    properties: Vec<(String, bool)>,
}

fn labels(scripts: &BTreeMap<String, Vec<u8>>, plugin: &str) -> Result<BTreeMap<String, String>> {
    let source = scripts
        .get(&format!(
            "{plugin}/Src/Resources/Localization/SourceStrings"
        ))
        .with_context(|| format!("{plugin} SourceStrings"))?;
    let prefix = format!("Studio.{}.", plugin.trim_end_matches("Plugin"));
    let mut strings = BTreeMap::new();
    for row in serde_json::from_slice::<Vec<serde_json::Value>>(source)? {
        if let Some(key) = row["key"].as_str().and_then(|s| s.strip_prefix(&prefix))
            && let Some(value) = row["values"]["en-us"]
                .as_str()
                .or(row["source"].as_str())
                .filter(|s| !s.is_empty())
        {
            strings.insert(key.to_owned(), value.to_owned());
        }
    }

    Ok(strings)
}

pub(super) fn export_strings(root: &Path, entries: &[Entry]) -> Result<BTreeMap<String, String>> {
    let path = entries
        .iter()
        .find(|e| {
            e.path.starts_with("BuiltInStandalonePlugins/") && e.path.ends_with("/AssetExport.rbxm")
        })
        .context("no AssetExport")?;
    labels(
        &rbx::strings(&fs::read(root.join(&path.path))?)?,
        "AssetExport",
    )
}

pub(super) fn extract(root: &Path, entries: &[Entry]) -> Result<Spec> {
    let path = entries
        .iter()
        .find(|e| e.path.starts_with("BuiltInPlugins/") && e.path.ends_with("/AssetImporter.rbxm"))
        .context("no AssetImporter")?;
    let scripts = rbx::strings(&fs::read(root.join(&path.path))?)?;
    let mut strings = labels(&scripts, "AssetImporter")?;
    for (name, root_name) in [
        ("Reimport", "ReimportPlugin"),
        ("AnimatedImageImporter", "AnimatedImageImporter"),
        ("AssetQualityValidation", "AssetQualityValidation"),
    ] {
        let suffix = format!("/{name}.rbxm");
        let Some(entry) = entries.iter().find(|e| e.path.ends_with(&suffix)) else {
            continue;
        };
        let plugin = rbx::strings(&fs::read(root.join(&entry.path))?)?;
        for (key, value) in labels(&plugin, root_name)? {
            strings.insert(format!("{name}.{key}"), value);
        }
    }
    let widths = module(&scripts, "/ImportQueue/MainView/AssetTable")?
        .tables()
        .iter()
        .find_map(|t| {
            let t = t.borrow();
            if t.items.len() != 6 {
                return None;
            }
            t.items
                .iter()
                .map(|v| match v {
                    V::Call(f, a) if &**f == "UDim.new" => match a.first()? {
                        V::Num(n) => Some(*n),
                        _ => None,
                    },
                    _ => None,
                })
                .collect()
        })
        .context("import queue column widths")?;
    let mut sections = BTreeMap::new();
    for class in ["Root", "Group", "Mesh", "Joint", "Material", "Base"] {
        let props = module(&scripts, &format!("/ImportDataProps/{class}Props"))?;
        let mut list = Vec::new();
        for t in props.tables() {
            let t = t.borrow();
            let Some(name) = text(&t, "Section") else {
                continue;
            };
            let mut properties = Vec::new();
            for prop in items(t.get("Properties")) {
                if let Some(field) = table(&prop) {
                    let field = field.borrow();
                    if let Some(key) = text(&field, "Name") {
                        properties
                            .push((key, matches!(field.get("Editable"), Some(V::Bool(true)))));
                    }
                }
            }
            list.push(Section { name, properties });
        }
        sections.insert(format!("{class}ImportData"), list);
    }
    Ok(Spec {
        strings,
        widths,
        sections,
    })
}
