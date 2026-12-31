//! Read the tool registry and theme from the installed plugin without running it.
use super::*;
use serde_json::json;

type Tokens = BTreeMap<(String, String), String>;

pub(super) fn extract(
    bytes: &[u8],
    palette: &[u8],
    root: &Path,
    foundation: &Tokens,
    extended: &Tokens,
    files: &mut BTreeMap<String, Vec<u8>>,
) -> Result<Vec<u8>> {
    let source = rbx::strings(bytes)?;
    let load = |name: &str| module(&source, &format!("TerrainEditor/Src/{name}"));
    let framework = |name: &str| {
        module(
            &source,
            &format!("TerrainEditor/Packages/_Index/DeveloperFramework/DeveloperFramework/{name}"),
        )
    };
    let mut tools = Vec::new();
    for tool in items(Some(&load("Tools")?.eval())) {
        let require = args(&tool, "require").context("terrain tool require")?;
        let [V::Path(path)] = &*require else {
            bail!("terrain tool path")
        };
        let name = path.rsplit('.').next().unwrap();
        if name == "Empty" {
            continue;
        }
        let init = load(&format!("Tools/{name}"))?.eval();
        let new = args(&init, ":new").with_context(|| format!("terrain tool {name}"))?;
        let [_, V::Path(id), V::Path(tab), ..] = &*new else {
            bail!("terrain tool {name} metadata")
        };
        tools.push((
            tab.rsplit('.').next().unwrap().to_string(),
            id.rsplit('.').next().unwrap().to_string(),
        ));
    }
    let theme = load("Resources/Theme")?.tables();
    let find = |key: &str| {
        theme
            .iter()
            .find(|t| t.borrow().get(key).is_some())
            .with_context(|| format!("TerrainEditor theme {key}"))
    };
    let toolbar = find("CellSize")?.borrow();
    let size = |key| -> Result<_> {
        let call = args(toolbar.get(key).context("toolbar metric")?, "fromOffset")
            .context("toolbar size")?;
        let [V::Num(w), V::Num(h)] = &*call else {
            bail!("terrain {key}")
        };
        Ok([*w, *h])
    };
    let materials = load("Util/getMaterials")?
        .tables()
        .into_iter()
        .flat_map(|table| table.borrow().items.clone())
        .filter_map(|v| match v {
            V::Path(path) => path.strip_prefix("Enum.Material.").map(str::to_owned),
            _ => None,
        })
        .collect::<Vec<_>>();
    ensure!(!materials.is_empty(), "terrain materials");
    let mut labels = BTreeMap::new();
    let strings = source
        .get("TerrainEditor/Src/Resources/Localization/SourceStrings")
        .context("terrain strings")?;
    for row in serde_json::from_slice::<Vec<serde_json::Value>>(strings)? {
        if let Some(key) = row["key"]
            .as_str()
            .and_then(|k| k.strip_prefix("Studio.TerrainEditor."))
        {
            labels.insert(key.to_owned(), row["source"].clone());
        }
    }
    let palette = rbx::strings(palette)?;
    let strings = palette
        .iter()
        .find(|(path, _)| path.ends_with("/TerrainPalette/Resources/Localization/SourceStrings"))
        .context("terrain palette strings")?
        .1;
    for row in serde_json::from_slice::<Vec<serde_json::Value>>(strings)? {
        if let Some(key) = row["key"].as_str().and_then(|k| {
            k.strip_prefix("Studio.TerrainPaletteEditor.Plugin.")
                .or_else(|| k.strip_prefix("Studio.Common.Action."))
        }) {
            labels.insert(format!("Palette.{key}"), row["source"].clone());
        }
    }

    // ToolSettings renders a DeveloperFramework Form: ExpandablePane sections of FormItem
    // rows. TerrainEditorMigrateFoundationFonts is off, so the Form keeps its own style and
    // the Toolbar its Button/Pane tiles, while the SimpleTab override always applies.
    let num = |t: &rbx::Tab, key: &str| match t.get(key) {
        Some(V::Num(n)) => Ok(*n),
        _ => bail!("Framework style {key}"),
    };
    let offset = |v: Option<&V>, i: usize| match v {
        Some(V::Call(f, a)) if f.starts_with("UDim2.") => match a.get(i) {
            Some(V::Num(n)) => Ok(*n),
            _ => bail!("UDim2 {f}"),
        },
        _ => bail!("not a UDim2"),
    };
    let form = framework("UI/Components/Form/style")?.eval();
    let form = table(&form).context("Form style")?;
    let item = form.borrow().get("FormItem").and_then(table);
    let item = item.context("FormItem style")?;
    let item = item.borrow();
    let settings = load("Components/ToolSettings")?.scan_tables(true);
    let label_height = settings
        .iter()
        .find_map(|t| num(&t.borrow(), "LabelHeight").ok())
        .context("ToolSettings LabelHeight")?;
    let pane = framework("UI/Components/ExpandablePane/style")?.tables();
    let header = pane
        .iter()
        .find(|t| t.borrow().get("Arrow").is_some())
        .context("ExpandablePane header")?
        .borrow();
    let content = pane
        .iter()
        .find_map(|t| t.borrow().get("Content").and_then(table))
        .context("ExpandablePane content")?;
    let header_text = header.get("Text").and_then(table).context("header text")?;
    let header_pad = header.get("Padding").and_then(table).context("pad")?;
    let arrow = header.get("Arrow").and_then(table).context("arrow")?;
    let arrow = arrow.borrow();
    let sprite = |v: Option<&V>| match v.and_then(|v| args(v, "Vector2.new")).as_deref() {
        Some([V::Num(x), V::Num(y)]) => Ok([*x as u32, *y as u32]),
        _ => bail!("arrow sprite"),
    };
    let [w, h] = sprite(arrow.get("ImageRectSize"))?;
    let collapsed = sprite(arrow.get("ImageRectOffset"))?;
    let expanded = arrow
        .fields
        .iter()
        .find_map(|(_, v)| table(v)?.borrow().get("ImageRectOffset").cloned());
    let expanded = sprite(expanded.as_ref())?;
    let Some(V::Str(image)) = arrow.get("Image") else {
        bail!("arrow image")
    };
    let asset = |uri: &str| -> Result<std::path::PathBuf> {
        let path = uri.strip_prefix("rbxasset://").context("asset uri")?;
        ["content", "StudioContent"]
            .map(|dir| root.join(dir).join(path))
            .into_iter()
            .find(|p| p.is_file())
            .with_context(|| format!("missing {uri}"))
    };
    let colors = colors(&source, foundation, extended, &asset, files)?;
    // The arrow's ImageColor3 is MainText, which multiplies the sprite per theme.
    let sheet = image::open(asset(image)?)?;
    for theme in THEMES {
        let tint = colors[theme]["MainText"].as_str().context("MainText")?;
        let tint = u32::from_str_radix(&tint[1..], 16)?.to_be_bytes();
        for (name, [x, y]) in [("collapsed", collapsed), ("expanded", expanded)] {
            let mut arrow = sheet.crop_imm(x, y, w, h).into_rgba8();
            for p in arrow.pixels_mut() {
                for c in 0..3 {
                    p[c] = (p[c] as u16 * tint[c + 1] as u16 / 255) as u8;
                }
            }
            let mut png = std::io::Cursor::new(Vec::new());
            arrow.write_to(&mut png, image::ImageFormat::Png)?;
            files.insert(
                format!("ui_icons/Terrain/{theme}/arrow_{name}.png"),
                png.into_inner(),
            );
        }
    }
    let tab = find("TopLineHeight")?.borrow();
    let tab_pad = tab.get("Padding").and_then(table).context("tab padding")?;
    let tab_pad =
        ["Left", "Top", "Right", "Bottom"].map(|k| num(&tab_pad.borrow(), k).unwrap_or_default());
    // SimpleTab sizes its row to `UDim2.fromOffset(0, height)`.
    let tab_height = framework("UI/Components/SimpleTab")?
        .all_calls("UDim2.fromOffset")
        .iter()
        .find_map(|c| match args(c, "fromOffset").as_deref() {
            Some([V::Num(w), V::Num(h)]) if *w == 0. => Some(*h),
            _ => None,
        })
        .context("SimpleTab height")?;
    let tile = load("Components/Toolbar/Tile")?.scan_tables(true);
    let tile = tile
        .iter()
        .find(|t| t.borrow().get("Spacing").is_some())
        .context("Tile pane")?
        .borrow();
    let round = framework("UI/Components/RoundBox/style")?.eval();
    let round = table(&round).context("RoundBox style")?;
    let slice = args(
        round.borrow().get("SliceCenter").context("slice")?,
        "Rect.new",
    );
    let Some([V::Num(radius), ..]) = slice.as_deref() else {
        bail!("RoundBox slice")
    };
    let constants = load("Resources/Constants")?.tables();
    let constants = constants
        .iter()
        .find(|t| t.borrow().get("MinWindowWidth").is_some())
        .context("terrain constants")?
        .borrow();
    let segment = framework("UI/Components/SegmentedButton/style")?.eval();
    let segment = table(&segment).context("SegmentedButton style")?;

    Ok(serde_json::to_vec(&json!({
        "tools": tools, "materials":materials, "labels": labels, "cell": size("CellSize")?,
        "gap": size("CellPadding")?, "icon": size("IconSize")?[0],
        "min_width": num(&constants, "MinWindowWidth")?,
        "min_height": num(&constants, "MinPanelHeight")?,
        "tile": {
            "text": num(&toolbar, "TextSize")?, "overflow_text": num(&toolbar, "OverflowTextSize")?,
            "overflow": num(&toolbar, "OverflowThreshold")?, "pad": num(&tile, "Padding")?,
            "gap": num(&tile, "Spacing")?, "radius": radius,
        },
        "tab": {
            "height": tab_height, "border": num(&tab, "BorderSize")?, "gap": num(&tab, "Spacing")?,
            "top_line": num(&tab, "TopLineHeight")?,
            "pad": tab_pad,
        },
        "form": {
            "label_height": label_height, "spacing": num(&item, "Spacing")?,
            "padding": num(&item, "Padding")?, "text": num(&item, "FontSize")?,
            "status": num(&item, "StatusIconSize")?,
            "content_gap": num(&content.borrow(), "Spacing")?,
            "segment_pad": num(&segment.borrow(), "TextPadding")?,
        },
        "header": {
            "height": offset(header.get("Size"), 3)?, "gap": num(&header, "Spacing")?,
            "pad": num(&header_pad.borrow(), "Left")?, "text": num(&header_text.borrow(), "TextSize")?,
            "arrow": w,
        },
        "colors": colors,
    }))?)
}

/// DeveloperFramework StyleKey colors of both themes: Dark/LightTheme's overrides through
/// Style/Colors and Style/ColorSystem to RbxDesignFoundations tokens.
fn colors(
    source: &BTreeMap<String, Vec<u8>>,
    foundation: &Tokens,
    extended: &Tokens,
    asset: &dyn Fn(&str) -> Result<std::path::PathBuf>,
    files: &mut BTreeMap<String, Vec<u8>>,
) -> Result<serde_json::Value> {
    let style = |name: &str| {
        module(
            source,
            &format!(
                "TerrainEditor/Packages/_Index/DeveloperFramework/DeveloperFramework/Style/{name}"
            ),
        )
    };
    let aliases = table(&style("Colors")?.eval()).context("Colors")?;
    let system = table(&style("ColorSystem")?.eval()).context("ColorSystem")?;
    let classes = style("ColorSystem/StudioColorClasses")?.tables();
    let mapped = style("ColorSystem/getStudioColorClassTheme")?
        .tables()
        .into_iter()
        .find(|t| t.borrow().get("MainText").is_some())
        .context("getStudioColorClassTheme")?;
    let mut out = json!({});
    for theme in THEMES {
        let overrides = style(&format!("Themes/{theme}Theme"))?
            .tables()
            .into_iter()
            .find(|t| t.borrow().get("MainBackground").is_some())
            .context("theme overrides")?;
        let rgba = |hex: &str| -> Option<[f64; 4]> {
            let v = u32::from_str_radix(hex.trim_start_matches('#'), 16).ok()?;
            let v = if hex.len() == 7 { v << 8 | 0xff } else { v };
            Some(v.to_be_bytes().map(|c| c as f64 / 255.))
        };
        // `Color.Extended.Gray.Gray_800`, `DarkMode.Surface.Surface_100` or the theme's own
        // `Color.Shift.Shift_200`, whatever expression led to the token table.
        let token = |path: &str| -> Option<[f64; 4]> {
            if let Some((_, rest)) = path.split_once("Extended.") {
                return rgba(extended.get(&("Extended".to_string(), rest.to_string()))?);
            }
            let (scope, rest) = ["DarkMode.", "LightMode.", "Color."]
                .into_iter()
                .find_map(|p| Some((p, path.split_once(p)?.1)))?;
            let scope = scope.strip_suffix("Mode.").unwrap_or(theme);
            rgba(foundation.get(&(scope.to_string(), rest.to_string()))?)
        };
        fn resolve(
            v: &V,
            aliases: &rbx::Table,
            system: &rbx::Table,
            token: &dyn Fn(&str) -> Option<[f64; 4]>,
        ) -> Option<[f64; 4]> {
            match v {
                V::Path(p) if p.ends_with(".Color3") => {
                    let [r, g, b, _] = token(p.strip_suffix(".Color3")?)?;
                    Some([r, g, b, 1.])
                }
                V::Path(p) => match p.split_once('[') {
                    // `ColorSystem.Gray[80]`: the numeric field or 1-based array slot.
                    Some((ramp, n)) => {
                        let n = n.strip_suffix(']')?;
                        let ramp = table(system.borrow().get(ramp)?)?;
                        let ramp = ramp.borrow();
                        let slot = ramp.get(n).cloned().or_else(|| {
                            ramp.items
                                .get(n.parse::<usize>().ok()?.checked_sub(1)?)
                                .cloned()
                        })?;
                        resolve(&slot, aliases, system, token)
                    }
                    None => resolve(aliases.borrow().get(p)?, aliases, system, token),
                },
                V::Call(f, a) => match (f.as_ref(), &a[..]) {
                    ("lighter" | "darker", [c, V::Num(t)]) => {
                        let c = resolve(c, aliases, system, token)?;
                        let to = if f.as_ref() == "lighter" { 1. } else { 0. };
                        Some(lerp4(c, [to; 4], *t))
                    }
                    (f, [_, to, V::Path(t)]) if f.ends_with(".Color3:Lerp") => {
                        let from = token(f.strip_suffix(".Color3:Lerp")?)?;
                        let to = resolve(to, aliases, system, token)?;
                        // `Transparency` is the token's alpha complement.
                        let t = 1. - token(t.strip_suffix(".Transparency")?)?[3];
                        Some(lerp4(from, to, t))
                    }
                    _ => None,
                },
                _ => None,
            }
        }
        let to_hex = |c: [f64; 4]| {
            let [r, g, b, a] = c.map(|v| (v * 255.).round() as u8);
            hex(r, g, b, a)
        };
        // getStudioColorClassTheme maps StyleKeys to StudioColorClasses[group][name][theme];
        // the theme's own overrides are joined over it.
        let class = |path: &str| {
            let (group, name) = path.strip_suffix("[?]")?.split_once('.')?;
            classes.iter().find_map(|t| {
                let group = table(t.borrow().get(group)?)?;
                let name = table(group.borrow().get(name)?)?;
                name.borrow().get(theme).cloned()
            })
        };
        let fields = mapped
            .borrow()
            .fields
            .iter()
            .filter_map(|(key, v)| match v {
                V::Path(p) => Some((key.clone(), class(p)?)),
                _ => None,
            })
            .chain(overrides.borrow().fields.iter().cloned())
            .collect::<Vec<_>>();
        let mut colors = serde_json::Map::new();
        for (key, v) in &fields {
            if let Some(c) = resolve(v, &aliases, &system, &token) {
                colors.insert(key.to_string(), to_hex(c).into());
            } else if let V::Str(uri) = v
                && key.starts_with("Checkbox")
            {
                let file = format!("ui_icons/Terrain/{theme}/{key}.png");
                files.insert(file.clone(), fs::read(asset(uri)?)?);
                colors.insert(key.to_string(), file.into());
            }
        }
        // Action.Activated is `blendColors(Surface_100, Shift_300).Color3`, a member of a
        // call result that the evaluator cannot follow.
        let [surface, shift] =
            ["Surface.Surface_100", "Shift.Shift_300"].map(|p| token(&format!("{theme}Mode.{p}")));
        let (surface, shift) = (surface.context("Surface_100")?, shift.context("Shift_300")?);
        let activated = lerp4(surface, shift, shift[3]);
        colors.insert("ActionActivated".into(), to_hex(activated).into());
        out[theme] = colors.into();
    }
    Ok(out)
}

fn lerp4(a: [f64; 4], b: [f64; 4], t: f64) -> [f64; 4] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        1.,
    ]
}
