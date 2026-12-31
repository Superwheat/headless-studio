//! RigGenerator's manifest lists preset modules in display order. Each returns a
//! masculine/feminine pair, a single outfit (Mannequin), or the current user's avatar.
use super::*;
use serde_json::{Value, json};

pub(super) fn extract(
    root: &Path,
    entries: &[Entry],
    shared: &BTreeMap<(String, String), String>,
) -> Result<Vec<u8>> {
    let model = entries
        .iter()
        .find(|e| e.path.starts_with("BuiltInPlugins/") && e.path.ends_with("/RigGenerator.rbxm"))
        .context("RigGenerator.rbxm")?;
    let scripts = rbx::strings(&fs::read(root.join(&model.path))?)?;
    let source = scripts
        .get("RigGenerator/Src/Resources/Localization/SourceStrings")
        .context("RigGenerator strings")?;
    let strings = serde_json::from_slice::<Vec<Value>>(source)?;
    let label = |key: &str| -> Result<&str> {
        let id = format!("Studio.RigGenerator.{key}");
        strings
            .iter()
            .find(|v| v["key"] == id)
            .and_then(|v| v["source"].as_str())
            .with_context(|| id)
    };
    let preset = |name: &str| -> Result<Value> {
        let ids = module(&scripts, &format!("/Src/RigPresets/{name}"))?.numbers();
        let outfits = match ids.as_slice() {
            [] if name == "UserAvatar" => None,
            [one] => Some([*one as u64; 2]),
            [m, f] => Some([*m as u64, *f as u64]),
            _ => bail!("unexpected {name} outfit choices"),
        };
        Ok(json!([label(&format!("RigPresetLabel.{name}"))?, outfits]))
    };
    let manifest = module(&scripts, "/Src/RigPresets/PresetManifest")?.eval();
    let mut presets = Vec::new();
    for entry in items(Some(&manifest)) {
        let V::Path(path) = entry else {
            bail!("expected a rig preset path")
        };
        presets.push(preset(path.rsplit('.').next().unwrap())?);
    }
    ensure!(!presets.is_empty(), "empty rig preset manifest");

    let metric = |path: &str, field: &str, call: &str, index: usize| -> Result<f64> {
        module(&scripts, path)?
            .tables()
            .iter()
            .find_map(|table| {
                let t = table.borrow();
                match t.get(field)? {
                    V::Num(n) if call.is_empty() => Some(*n),
                    v => match args(v, call)?.get(index)? {
                        V::Num(n) => Some(*n),
                        _ => None,
                    },
                }
            })
            .with_context(|| format!("{path}.{field}"))
    };
    let selector = "/Src/Components/RigSelector";
    let list = "/Src/Components/RigList";
    let radio = "/UI/Components/RadioButton/style";

    // DeveloperFramework Style/ColorSystem maps Gray[10..120] to Extended.Gray_100..1200.
    let gray = |n: u32| {
        let suffix = format!(".Gray_{n}0");
        shared
            .iter()
            .find(|((_, k), _)| k.ends_with(&suffix))
            .map(|(_, v)| v)
            .with_context(|| suffix)
    };
    Ok(serde_json::to_vec(&json!({
        "title": label("Plugin.Text")?,
        "rig_type": label("Menu.RigType")?,
        "body_shape": label("Menu.BodyShape")?,
        "shapes": [label("BodyShape.Masculine")?, label("BodyShape.Feminine")?],
        "mannequin": preset("MannequinAvatar")?,
        "presets": presets,
        "width": metric(selector, "Size", "UDim2.fromOffset", 0)?,
        "padding": metric(selector, "Padding", "", 0)?,
        "spacing": metric(selector, "Spacing", "", 0)?,
        "button_height": metric(list, "Size", "UDim2.new", 3)?,
        "button_gap": metric(list, "Spacing", "", 0)?,
        "radio_size": metric(radio, "ImageSize", "UDim2.fromOffset", 0)?,
        "radio_gap": metric(radio, "Padding", "", 0)?,
        "radius": metric("/UI/Components/RoundBox/style", "SliceCenter", "Rect.new", 0)?,
        "dark": [gray(110)?, gray(80)?, gray(30)?, gray(100)?, gray(10)?],
        "light": ["#FFFFFF", gray(50)?, "#000000", "#FFFFFF", "#000000"],
        "light_pressed": gray(40)?,
    }))?)
}
