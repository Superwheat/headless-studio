//! Declarative parts of SceneAnalysis.rbxm. No plugin code is bundled.
use super::*;
use serde_json::json;

fn rgb(color: &V) -> Option<u32> {
    if let Some(a) = args(color, "fromHex")
        && let [V::Str(s)] = a.as_ref()
    {
        return u32::from_str_radix(s.trim_start_matches('#'), 16).ok();
    }
    let a = args(color, "fromRGB")?;
    let [V::Num(r), V::Num(g), V::Num(b)] = a.as_ref() else {
        return None;
    };
    Some((*r as u32) << 16 | (*g as u32) << 8 | *b as u32)
}

const FIXES: &str = "SceneAnalysisBugfixesMay2026";

pub(super) fn extract(scripts: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>> {
    let labels = plugin_labels(scripts, "SceneAnalysis")?;

    let mut columns = BTreeMap::new();
    for (path, bytecode) in scripts {
        let Some((view, file)) = path
            .strip_prefix("SceneAnalysis/Src/Queries/")
            .and_then(|s| s.split_once("View/"))
        else {
            continue;
        };
        if !file.starts_with("Fetch") {
            continue;
        }
        let mut cols = Vec::new();
        for t in rbx::load(bytecode)?.tables() {
            let t = t.borrow();
            if let (Some(id), Some(header), Some(V::Num(width)), Some(V::Num(priority))) = (
                text(&t, "id"),
                text(&t, "headerText"),
                t.get("idealWidth"),
                t.get("priority"),
            ) {
                let num = |k| match t.get(k) {
                    Some(V::Num(n)) => *n,
                    _ => 0.,
                };
                let key = format!(
                    "ColumnHeaders.{}",
                    text(&t, "headerKey").unwrap_or_default()
                );
                let title = labels.get(&key).unwrap_or(&header);
                cols.push((
                    num("order"),
                    json!({"id": id, "title": title, "width": width, "share": num("width"), "priority": priority}),
                ));
            }
        }
        ensure!(!cols.is_empty(), "no columns for {view}");
        cols.sort_by(|a, b| a.0.total_cmp(&b.0));
        columns.insert(view, cols.into_iter().map(|c| c.1).collect::<Vec<_>>());
    }
    let style =
        table(&module(scripts, "/Resources/StyleConstants")?.eval()).context("scene style")?;
    let mut metrics = BTreeMap::new();
    for (k, v) in &style.borrow().fields {
        if let V::Num(n) = v {
            metrics.insert(k.to_string(), *n);
        }
    }
    // ColorRamps picks some ramps by a flag the install decides at run time.
    let mut triangles = BTreeMap::new();
    let mut ramps = |on| -> Result<BTreeMap<String, Vec<u32>>> {
        let chunk = module(scripts, "/Resources/ColorRamps")?;
        let ramps = table(&chunk.eval_with(&[(FIXES, on)])).context("scene colors")?;
        let ramps = ramps.borrow();
        if !on && let Some(categories) = ramps.get("TriangleCategories").and_then(table) {
            for (name, value) in &categories.borrow().fields {
                if let Some(color) = rgb(value) {
                    triangles.insert(name.to_string(), color);
                }
            }
        }
        Ok(ramps
            .fields
            .iter()
            .map(|(name, value)| {
                let ramp: Vec<_> = items(Some(value)).iter().filter_map(rgb).collect();
                (name.to_string(), ramp)
            })
            .filter(|(_, ramp)| !ramp.is_empty())
            .collect())
    };
    let colors = ramps(false)?;
    let mut fixed_colors = ramps(true)?;
    fixed_colors.retain(|name, ramp| colors.get(name) != Some(ramp));
    let mut themes = BTreeMap::new();
    for theme in THEMES {
        let style = module(scripts, &format!("/Resources/PluginStyles{theme}Theme"))?
            .tables()
            .into_iter()
            .find(|t| t.borrow().get("TreemapSurfaceColor").is_some())
            .context("scene theme")?;
        let style = style.borrow();
        // RGBA, with alpha from the token's `…Transparency` sibling.
        let color = |k: &'static str| {
            let alpha = match style.get(&format!("{k}Transparency")) {
                Some(V::Num(t)) => ((1. - t) * 255.).round() as u32,
                _ => 255,
            };
            style
                .get(k)
                .and_then(rgb)
                .map(|c| c << 8 | alpha)
                .context(k)
        };
        for key in ["FontSize_250", "FontSize_300"] {
            if let Some(V::Num(n)) = style.get(key) {
                metrics.insert(key.into(), *n);
            }
        }
        themes.insert(
            theme,
            json!({
                "map": color("TreemapSurfaceColor")?,
                "panel":color("SemanticColorSurface100")?,
                "text":color("SemanticColorContentEmphasis")?,
                "selected":color("SemanticColorSystemEmphasis")?,
                "content":color("SemanticColorContentDefault")?,
                "stroke":color("ColorStrokeDefault")?
            }),
        );
    }
    Ok(serde_json::to_vec(
        &json!({"labels": labels, "columns": columns, "metrics": metrics, "colors": colors, "fixed_colors": fixed_colors, "themes":themes, "triangles":triangles}),
    )?)
}
