//! MannequinSelector associates each Enum.RigLabel with pixel coordinates in
//! the shipped mannequin texture. Read both from each component's props table.
use super::*;
use serde_json::{Value, json};

pub(super) fn extract(
    root: &Path,
    entries: &[Entry],
    files: &mut BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    let model = entries
        .iter()
        .find(|e| {
            e.path.starts_with("BuiltInPlugins/")
                && e.path.ends_with("/AdaptiveAnimationSupport.rbxm")
        })
        .context("AdaptiveAnimationSupport.rbxm")?;
    let scripts = rbx::strings(&fs::read(root.join(&model.path))?)?;
    let source = scripts
        .get("AdaptiveAnimationSupport/Src/Resources/Localization/SourceStrings")
        .context("Adaptive Animation localization")?;
    let labels: BTreeMap<_, _> = serde_json::from_slice::<Vec<Value>>(source)?
        .into_iter()
        .filter_map(|v| {
            Some((
                v["key"]
                    .as_str()?
                    .strip_prefix("Studio.AdaptiveAnimationSupport.")?
                    .to_owned(),
                v["source"].clone(),
            ))
        })
        .collect();
    let mut dots = BTreeMap::new();
    let mut optional = Vec::new();
    for props in module(&scripts, "/Src/Components/MannequinSelector")?.scan_tables(true) {
        let t = props.borrow();
        if let Some(V::Path(label)) = t.get("jointLabel")
            && let Some(label) = label.strip_prefix("Enum.RigLabel.")
            && let Some([V::Num(x), V::Num(y)]) = t
                .get("position")
                .and_then(|v| args(v, "Vector2.new"))
                .as_deref()
        {
            dots.insert(label.to_owned(), [*x, *y]);
            if matches!(t.get("optional"), Some(V::Bool(true))) {
                optional.push(label.to_owned());
            }
        }
    }
    ensure!(!dots.is_empty(), "body mannequin labels");
    let mut hand = BTreeMap::new();
    for positions in module(&scripts, "/Src/Components/HandMannequinSelector")?.tables() {
        let t = positions.borrow();
        if t.get("Thumb1").is_some() {
            for (name, value) in &t.fields {
                if let Some([V::Num(x), V::Num(y)]) = args(value, "Vector2.new").as_deref() {
                    hand.insert(name.to_string(), [*x, *y]);
                }
            }
        }
    }
    let mut clips = Vec::new();
    for t in module(
        &scripts,
        "/Src/Components/PreviewToolbar/usePreviewPlaybackItems",
    )?
    .tables()
    {
        let t = t.borrow();
        if let (Some(V::Str(name)), Some(V::Str(id))) = (t.get("name"), t.get("animationId")) {
            clips.push((name.to_string(), id.to_string()));
        }
    }
    ensure!(!clips.is_empty(), "adaptive preview animations");
    let mut resources = BTreeMap::new();
    for t in module(&scripts, "/Src/Resources/Constants")?.tables() {
        for (field, v) in &t.borrow().fields {
            if let V::Str(s) = v {
                if let Some(path) = s.strip_prefix("rbxasset://textures/AdaptiveAnimationSupport/")
                {
                    let rel = format!("textures/AdaptiveAnimationSupport/{path}");
                    let file = root.join("StudioContent").join(&rel);
                    if !file.is_file() {
                        continue;
                    }
                    files.insert(format!("content/{rel}"), fs::read(file)?);
                }
                resources.insert(field.to_string(), s.to_string());
            }
        }
    }
    files.insert(
        "adaptive_animation.json".into(),
        serde_json::to_vec(&json!({
            "labels":labels,"dots":dots,"hand":hand,"optional":optional,"resources":resources,"clips":clips
        }))?,
    );
    Ok(())
}
