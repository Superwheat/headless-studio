//! PluginManagement's ManagementApp: the Plugin Management window's strings, layout constants,
//! images and the DeveloperFramework StudioTheme colours its makeTheme names.
//! A StyleKey resolves through makeTheme's overrides (StudioTheme.new snaps them to the
//! nearest ColorSystem colour), then {Dark,Light}Theme, then the StudioColorClasses entry
//! getStudioColorClassTheme names. ColorSystem[n] is Foundation's Extended palette.
use super::*;
use serde_json::{Map, Value, json};

type Rgb = [f64; 3];

pub(super) fn extract(
    scripts: &BTreeMap<String, Vec<u8>>,
    root: &Path,
    shared: &str,
    modes: &str,
    files: &mut BTreeMap<String, Vec<u8>>,
) -> Result<Vec<u8>> {
    let source = scripts
        .iter()
        .find(|(p, _)| p.ends_with("/Src/Resources/SourceStrings"))
        .context("PluginManagement strings")?
        .1;
    let text: Map<String, Value> = serde_json::from_slice::<Vec<Value>>(source)?
        .iter()
        .filter_map(|v| {
            let key = v["key"]
                .as_str()?
                .strip_prefix("Studio.PluginInstallation.")?;
            Some((key.to_owned(), v["source"].clone()))
        })
        .collect();
    let numbers = |t: &rbx::Tab| -> Map<String, Value> {
        t.fields
            .iter()
            .filter_map(|(k, v)| match v {
                V::Num(n) => Some((k.to_string(), json!(n))),
                _ => None,
            })
            .collect()
    };
    let mut constants = module(scripts, "/Src/Util/Constants")?
        .tables()
        .into_iter()
        .find(|t| t.borrow().get("HEADER_HEIGHT").is_some())
        .map(|t| numbers(&t.borrow()))
        .context("PluginManagement constants")?;
    let dropdown = module(scripts, "/UI/Components/DropdownMenu/style")?
        .tables()
        .into_iter()
        .find(|t| t.borrow().get("MaxHeight").is_some())
        .context("PluginManagement DropdownMenu style")?;
    for (key, value) in numbers(&dropdown.borrow()) {
        constants.insert(format!("DropdownMenu.{key}"), value);
    }
    // Each component's images.
    let mut images = Map::new();
    for name in [
        "ManagementMainView",
        "PluginHolder",
        "LocalPluginEntry",
        "PluginEntry",
        "HttpRequestOverview",
        "PluginDetails/DetailsTopBar",
        "PluginDetails/FileAccessHolder",
    ] {
        let list: Vec<_> = module(scripts, &format!("/Src/Components/{name}"))?
            .tables()
            .iter()
            .filter_map(|t| match t.borrow().get("Image")? {
                V::Str(s) => Some(json!(&**s)),
                _ => None,
            })
            .collect();
        images.insert(name.into(), list.into());
    }
    let radius = module(scripts, "/UI/Components/RoundBox/style")?
        .all_calls("Rect.new")
        .first()
        .and_then(|v| args(v, "Rect.new"))
        .and_then(|a| match a.first() {
            Some(V::Num(n)) => Some(*n),
            _ => None,
        })
        .context("RoundBox SliceCenter")?;
    let (images, colors) = (Value::from(images), colors(scripts, shared, modes)?);
    // rbxasset:// falls back to StudioContent, which the bundle does not carry.
    for path in [&images, &colors].into_iter().flat_map(strings) {
        let Some(path) = path.strip_prefix("rbxasset://") else {
            continue;
        };
        let studio = root.join("StudioContent").join(path);
        if !root.join("content").join(path).is_file() && studio.is_file() {
            files.insert(format!("content/{path}"), fs::read(studio)?);
        }
    }
    Ok(serde_json::to_vec(&json!({
        "text": text,
        "constants": constants,
        "images": images,
        "radius": radius,
        "colors": colors,
    }))?)
}

fn colors(scripts: &BTreeMap<String, Vec<u8>>, shared: &str, modes: &str) -> Result<Value> {
    // ColorSystem.Cat[n]: Foundation's Extended.Cat_{n}0, and Cat_100 for n = 0.
    let mut system: Vec<(String, Rgb)> = Vec::new();
    for line in section(shared, "local function createExtended") {
        if let Some((name, rgb)) = rgb_token(line) {
            system.push((name, rgb));
        }
    }
    let palette = |path: &str| -> Option<Rgb> {
        let (cat, n) = path.trim_end_matches(']').split_once('[')?;
        let cat = cat.rsplit('.').next()?;
        let n: u32 = n.parse().ok()?;
        let name = format!("{cat}_{}", if n == 0 { 100 } else { n * 10 });
        system.iter().find(|(k, _)| *k == name).map(|(_, c)| *c)
    };
    let theme = |name: &str| -> Result<rbx::Tab> {
        let mut out = rbx::Tab::default();
        for t in module(scripts, &format!("/Style/Themes/{name}Theme"))?.tables() {
            for (k, v) in &t.borrow().fields {
                out.fields.push((k.clone(), v.clone()));
            }
        }
        Ok(out)
    };
    let named = module(scripts, "/DeveloperFramework/Style/Colors")?
        .tables()
        .into_iter()
        .find(|t| t.borrow().get("Blue_Dark").is_some())
        .context("Framework Colors")?;
    let classes = module(scripts, "/ColorSystem/StudioColorClasses")?
        .tables()
        .into_iter()
        .find(|t| t.borrow().get("Text").is_some())
        .context("StudioColorClasses")?;
    let class_of: BTreeMap<String, String> =
        module(scripts, "/ColorSystem/getStudioColorClassTheme")?
            .tables()
            .iter()
            .flat_map(|t| t.borrow().fields.clone())
            .filter_map(|(k, v)| match v {
                V::Path(p) => Some((k.to_string(), p.trim_end_matches("[?]").to_owned())),
                _ => None,
            })
            .collect();
    let make = module(scripts, "/Src/Resources/makeTheme")?.tables();
    let overrides: Vec<_> = make
        .iter()
        .filter(|t| {
            t.borrow()
                .fields
                .iter()
                .any(|(k, _)| k.ends_with("StyleKey.EmphasisTextColor"))
        })
        .collect();
    ensure!(overrides.len() == 2, "makeTheme overrides");
    let keys = make
        .iter()
        .find(|t| t.borrow().get("BackgroundColor").is_some())
        .context("makeTheme keys")?
        .borrow()
        .fields
        .clone();
    // getClosestColorSystemColor: deprecated palette colours keep their slot, others snap
    // to the nearest ColorSystem colour.
    let deprecated = module(scripts, "/ColorSystem/ColorSystem_Deprecated")?.tables();
    let snap = |c: Rgb| -> Rgb {
        for t in &deprecated {
            for (cat, v) in &t.borrow().fields {
                let Some(items) = table(v) else { continue };
                for (i, item) in items.borrow().items.iter().enumerate() {
                    let old = args(item, "Color3.fromHex").and_then(|a| match a.first() {
                        Some(V::Str(h)) => parse_hex(h),
                        _ => None,
                    });
                    let slot = if i == 0 { 0 } else { i + 1 };
                    if old == Some(c)
                        && let Some(new) = palette(&format!("{cat}[{slot}]"))
                    {
                        return new;
                    }
                }
            }
        }
        let distance = |a: &Rgb| (0..3).map(|i| (a[i] - c[i]).powi(2)).sum::<f64>();
        system
            .iter()
            .map(|(_, rgb)| *rgb)
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
            .unwrap_or(c)
    };
    let mut out = Map::new();
    for (index, name) in THEMES.into_iter().enumerate() {
        let theme_table = theme(name)?;
        let own = overrides[index].borrow();
        let mode = section(modes, &format!("local function create{name}"));
        let resolve = |v: &V| -> Option<Rgb> {
            let mut v = v.clone();
            for _ in 0..4 {
                v = match &v {
                    V::Path(p) if p.contains('[') => return palette(p),
                    V::Path(p) => named.borrow().get(p)?.clone(),
                    V::Call(f, a) if f.ends_with("Color3.fromRGB") => {
                        let n: Vec<f64> = a
                            .iter()
                            .filter_map(|x| match x {
                                V::Num(n) => Some(*n),
                                _ => None,
                            })
                            .collect();
                        return (n.len() == 3).then(|| [n[0], n[1], n[2]]);
                    }
                    V::Call(f, a) if matches!(&**f, "lighter" | "darker") => {
                        let [V::Path(base), V::Num(t)] = &a[..] else {
                            return None;
                        };
                        let base = palette(match named.borrow().get(base)? {
                            V::Path(p) => p,
                            _ => return None,
                        })?;
                        let to = if &**f == "lighter" { 255. } else { 0. };
                        return Some(base.map(|c| c + (to - c) * t));
                    }
                    // Shift_200:Lerp(Surface_100, Shift_200.Transparency), from the mode's tokens.
                    V::Call(f, a) if f.ends_with(".Color3:Lerp") => {
                        let token = |p: &str| -> Option<(Rgb, f64)> {
                            let leaf = p.rsplit('.').nth(1)?;
                            mode.iter().find_map(|l| {
                                let (k, rgb) = rgb_token(l)?;
                                (k == leaf).then(|| (rgb, transparency(l).unwrap_or(0.)))
                            })
                        };
                        let (from, t) = token(f.trim_end_matches(":Lerp"))?;
                        let (to, _) = token(match a.get(1)? {
                            V::Path(p) => p,
                            _ => return None,
                        })?;
                        return Some([0, 1, 2].map(|i| from[i] + (to[i] - from[i]) * t));
                    }
                    _ => return None,
                };
            }
            None
        };
        let style = |key: &str| -> Option<Rgb> {
            if let Some(v) = own
                .fields
                .iter()
                .find(|(k, _)| k.ends_with(&format!(".{key}")))
            {
                return resolve(&v.1).map(snap);
            }
            if let Some(v) = theme_table.get(key) {
                return resolve(v);
            }
            let path = class_of.get(key)?;
            let mut t = classes.clone();
            for part in path.split('.') {
                let next = table(t.borrow().get(part)?)?;
                t = next;
            }
            resolve(t.borrow().get(name)?)
        };
        let mut colors = Map::new();
        // The theme's own keys, then the Framework keys the Button and RoundBox styles and
        // BaseTheme's default TextColor use.
        let framework = [
            "MainText",
            "Button",
            "ButtonHover",
            "ButtonDisabled",
            "ButtonPressed",
            "ButtonText",
            "ButtonTextDisabled",
            "DialogMainButton",
            "DialogMainButtonHover",
            "DialogMainButtonText",
            "MainBackground",
            "Border",
        ];
        for (key, v) in keys.iter().map(|(k, v)| (k.to_string(), v.clone())).chain(
            framework
                .iter()
                .map(|k| (k.to_string(), V::Path(format!("Style.StyleKey.{k}").into()))),
        ) {
            let rgb = match &v {
                V::Num(n) => {
                    colors.insert(key, json!(n));
                    continue;
                }
                V::Path(p) if p.contains("StyleKey.") => {
                    style(p.rsplit('.').next().unwrap_or_default())
                }
                other => resolve(other),
            };
            if let Some([r, g, b]) = rgb {
                colors.insert(
                    key,
                    hex(r.round() as u8, g.round() as u8, b.round() as u8, 255).into(),
                );
            }
        }
        // makeTheme's Separator style; StudioTheme.new snaps only top-level colours.
        if let Some(separator) = own.get("Separator").and_then(table) {
            let separator = separator.borrow();
            if let Some([r, g, b]) = separator.get("Color").and_then(&resolve) {
                let [r, g, b] = [r, g, b].map(|c| c.round() as u8);
                colors.insert("SeparatorColor".into(), hex(r, g, b, 255).into());
            }
            if let Some(V::Num(n)) = separator.get("StretchMargin") {
                colors.insert("SeparatorStretchMargin".into(), json!(n));
            }
        }
        // ToggleButton's and Checkbox's images.
        for key in [
            "ToggleOnImage",
            "ToggleOffImage",
            "ToggleDisabledImage",
            "ToggleDisabledAndSelectedImage",
            "CheckboxCheckedImage",
            "CheckboxUncheckedImage",
            "CheckboxDisabledImage",
        ] {
            if let Some(V::Str(uri)) = theme_table.get(key) {
                colors.insert(key.into(), json!(&**uri));
            }
        }
        out.insert(name.into(), colors.into());
    }
    Ok(out.into())
}

fn strings(v: &Value) -> Vec<&str> {
    match v {
        Value::String(s) => vec![s.as_str()],
        Value::Array(a) => a.iter().flat_map(strings).collect(),
        Value::Object(m) => m.values().flat_map(strings).collect(),
        _ => Vec::new(),
    }
}

/// The lines of a Foundation token function, from its header to the next one.
fn section<'a>(source: &'a str, header: &str) -> Vec<&'a str> {
    source
        .lines()
        .skip_while(|l| !l.starts_with(header))
        .skip(1)
        .take_while(|l| !l.starts_with("local function"))
        .collect()
}

/// `Name = { Color3 = Color3.fromRGB(r, g, b), Transparency = t },`
fn rgb_token(line: &str) -> Option<(String, Rgb)> {
    let (name, rest) = line.trim().split_once(" = { Color3 = Color3.fromRGB(")?;
    let rgb: Vec<f64> = rest
        .split(')')
        .next()?
        .split(", ")
        .filter_map(|c| c.parse().ok())
        .collect();
    (rgb.len() == 3).then(|| (name.to_owned(), [rgb[0], rgb[1], rgb[2]]))
}

fn transparency(line: &str) -> Option<f64> {
    line.split("Transparency = ")
        .nth(1)?
        .trim_end_matches([' ', '}', ','])
        .parse()
        .ok()
}

fn parse_hex(h: &str) -> Option<Rgb> {
    let n = u32::from_str_radix(h.trim_start_matches('#'), 16).ok()?;
    Some([(n >> 16) as f64, (n >> 8 & 255) as f64, (n & 255) as f64])
}
