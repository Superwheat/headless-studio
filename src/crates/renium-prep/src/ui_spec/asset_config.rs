//! The texts and sizes of Toolbox's window Asset Configuration and of ConvertToPackage, the
//! cut-down copy of it.
use super::*;

#[derive(Serialize)]
pub(super) struct Spec {
    strings: BTreeMap<String, String>,
    /// `Src/Util/AssetConfigConstants`: WIDTH, HEIGHT, TITLE_GUTTER_WIDTH and the limits.
    constants: BTreeMap<String, f64>,
    /// ConvertToPackage's window, from `Bin/main`.
    convert: [f64; 2],
}

pub(super) fn extract(root: &Path, entries: &[Entry]) -> Result<Spec> {
    let plugin = |name: &str| {
        let file = format!("/{name}.rbxm");
        let entry = entries
            .iter()
            .find(|e| e.path.starts_with("BuiltIn") && e.path.ends_with(&file))
            .with_context(|| format!("no {name}"))?;
        rbx::strings(&fs::read(root.join(&entry.path))?)
    };
    let (convert, toolbox) = (plugin("ConvertToPackage")?, plugin("Toolbox")?);
    let found = |scripts, suffix: &str, field: &str| {
        module(scripts, suffix)?
            .tables()
            .into_iter()
            .find(|t| t.borrow().get(field).is_some())
            .with_context(|| format!("{suffix} {field}"))
    };
    let constants = found(
        &toolbox,
        "/Src/Util/AssetConfigConstants",
        "NAME_CHARACTER_LIMIT",
    )?
    .borrow()
    .fields
    .iter()
    .filter_map(|(k, v)| match v {
        V::Num(n) => Some((k.to_string(), *n)),
        _ => None,
    })
    .collect();
    let gui = found(&convert, "ConvertToPackage/Bin/main", "MinSize")?;
    let size = match args(gui.borrow().get("Size").context("gui Size")?, "Vector2.new").as_deref() {
        Some([V::Num(w), V::Num(h)]) => [*w, *h],
        _ => bail!("ConvertToPackage gui size"),
    };
    let mut strings = plugin_labels(&convert, "ConvertToPackage")?;
    strings.extend(
        plugin_labels(&toolbox, "Toolbox")?
            .into_iter()
            .filter(|(key, _)| {
                [
                    "AssetConfig",
                    "AssetUploadResult.",
                    "ModelUploadWarning.",
                    "Common.",
                    "General.",
                ]
                .iter()
                .any(|p| key.starts_with(p))
            }),
    );
    Ok(Spec {
        strings,
        constants,
        convert: size,
    })
}
