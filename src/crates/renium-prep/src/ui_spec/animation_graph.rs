//! The node picker registers its compositors via Enum.AnimationNodeType imports.
use super::*;
use serde_json::{Value, json};

pub(super) fn extract(root: &Path, entries: &[Entry]) -> Result<Vec<u8>> {
    let model = entries
        .iter()
        .find(|e| {
            e.path.starts_with("BuiltInStandalonePlugins/")
                && e.path.ends_with("/AnimationGraphEditor.rbxm")
        })
        .context("AnimationGraphEditor.rbxm")?;
    let scripts = rbx::strings(&fs::read(root.join(&model.path))?)?;
    let source = scripts
        .get("AnimationGraphEditor/Src/Resources/Localization/SourceStrings")
        .context("graph localization")?;
    let labels: BTreeMap<_, _> = serde_json::from_slice::<Vec<Value>>(source)?
        .into_iter()
        .filter_map(|v| {
            let key = v["key"].as_str()?.strip_prefix("Common.AnimationEditor.")?;
            let key = key
                .strip_prefix("Menu.")
                .or_else(|| key.strip_prefix("Toolbar."))
                .or_else(|| key.strip_prefix("ContextToolbar."))
                .or_else(|| key.strip_prefix("GraphNotPlayedBanner."))
                .or_else(|| {
                    (key.starts_with("Mask") || key == "StateMachine.Open").then_some(key)
                })?;
            Some((key.to_owned(), v["source"].clone()))
        })
        .collect();
    let mut library = vec![];
    for path in module(
        &scripts,
        "/AnimationEditor/Contexts/NodeLibraryContextProvider",
    )?
    .imports()
    {
        if let Some(name) = path.strip_prefix("Enum.AnimationNodeType.")
            && name != "GraphOutput"
            && !library.iter().any(|k| k == name)
        {
            library.push(name.to_owned());
        }
    }
    ensure!(!library.is_empty(), "graph compositor library");
    let constants = module(&scripts, "/AnimationEditor/Util/Constants")?.tables();
    let metric = |key: &str| {
        constants
            .iter()
            .find_map(|t| match t.borrow().get(key)? {
                V::Num(n) => Some(*n),
                _ => None,
            })
            .with_context(|| key.to_string())
    };
    Ok(serde_json::to_vec(&json!({
        "library":library,"labels":labels,"width":metric("CHILD_WIDTH")?,
        "height":metric("WELL_KNOWN_HEADER_HEIGHT")?,
    }))?)
}
