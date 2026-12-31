//! The audio editors' PluginStyles: every rule's properties and every token, resolved to plain
//! values by `Package.Theme`, selector and property. Tokens sit under the selector `$`, nested
//! rules join their selectors with a space, colors are `#RRGGBB` and other constructors become
//! their numeric arguments. Like other UI metrics, zeroes are omitted: a missing number is 0.
use super::*;
use serde_json::{Value, json};

mod framework;

pub(super) type Styles = BTreeMap<String, BTreeMap<String, BTreeMap<String, Value>>>;
/// Bundle files written next to the styles: path and bytes.
type Files = Vec<(String, Vec<u8>)>;

fn value(sheets: &Sheets, v: &V) -> Option<Value> {
    Some(match v {
        V::Num(n) if *n != 0. => json!(n),
        V::Bool(b) => json!(b),
        V::Str(s) => match s.strip_prefix('$') {
            Some(token) => value(sheets, &sheets.token(token)?)?,
            None if !s.is_empty() => json!(&**s),
            None => return None,
        },
        V::Path(p) => json!(p.rsplit('.').next()?),
        V::Call(f, a) => {
            let n = a
                .iter()
                .map(|v| match v {
                    V::Num(n) => Some(*n),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()?;
            match (f.rsplit('.').next()?, &n[..]) {
                ("fromRGB", &[r, g, b]) => json!(hex(r as u8, g as u8, b as u8, 255)),
                ("new", &[r, g, b]) if f.ends_with("Color3.new") => {
                    let [r, g, b] = [r, g, b].map(|c| (c * 255.).round() as u8);
                    json!(hex(r, g, b, 255))
                }
                _ if n.iter().any(|n| *n != 0.) => json!(n),
                _ => return None,
            }
        }
        _ => return None,
    })
}

fn rules(
    sheets: &Sheets,
    out: &mut BTreeMap<String, BTreeMap<String, Value>>,
    at: &str,
    list: &[V],
) {
    for rule in list {
        let Some(a) = args(rule, "createStyleRule") else {
            continue;
        };
        let Some(V::Str(selector)) = a.first() else {
            continue;
        };
        let selector = format!("{at} {selector}").trim_start().to_string();
        for (key, v) in a
            .get(1)
            .and_then(table)
            .iter()
            .flat_map(|t| t.borrow().fields.clone())
        {
            if let Some(v) = value(sheets, &v) {
                out.entry(selector.clone())
                    .or_default()
                    .insert(key.to_string(), v);
            }
        }
        rules(sheets, out, &selector, &items(a.get(2)));
    }
}

/// The styles, and DeveloperFramework's ArrowIcon image tinted by its rule for each theme as
/// `ui_icons/DeveloperFramework/<Theme>/ArrowIcon.png`.
pub(super) fn styles(
    root: &Path,
    packages: &[(&str, &BTreeMap<String, Vec<u8>>)],
    monitor: &BTreeMap<String, Vec<u8>>,
) -> Result<(Styles, Files)> {
    let mut out = Styles::new();
    // The Activity Monitor's lookback graph colors its backdrop and curve with literals.
    let mut colors = Vec::new();
    module(monitor, "/Src/Components/LookbackBar")?.visit_calls(false, |name, args| {
        if let ("Color3.fromHex", [V::Str(hex)]) = (name, args) {
            colors.push(json!(hex.to_uppercase()));
        }
    });
    ensure!(colors.len() == 2, "LookbackBar colors {colors:?}");
    let lookback: BTreeMap<_, _> = ["Backdrop".into(), "ActivityCurve".into()]
        .into_iter()
        .zip(colors)
        .collect();
    for theme in THEMES {
        out.insert(
            format!("AudioActivityMonitor.{theme}"),
            BTreeMap::from([("LookbackBar".into(), lookback.clone())]),
        );
    }
    for (name, scripts) in packages {
        for theme in THEMES {
            let framework = framework::load(scripts, theme)
                .with_context(|| format!("{name} DeveloperFramework {theme}"))?;
            // Theme tokens first, so they win over the base sheet's.
            let mut sheets = Sheets::default();
            if let Ok(sheet) = module(scripts, &format!("/Src/Resources/PluginStyles{theme}Theme"))
            {
                sheets.add(sheet.eval())?;
            }
            sheets
                .add(module(scripts, "/Src/Resources/PluginStyles")?.eval())
                .with_context(|| format!("{name} PluginStyles"))?;
            // The plugin's sheet derives from StudioDesign, so its rules and tokens win.
            sheets.tokens.extend(framework.tokens);
            let mut map = framework.legacy;
            rules(&sheets, &mut map, "", &framework.rules);
            rules(&sheets, &mut map, "", &sheets.rules);
            let tokens = map.entry("$".into()).or_default();
            // StudioPalette only resolves the others.
            for t in &sheets.tokens[..sheets.tokens.len() - 1] {
                for (key, v) in &t.borrow().fields {
                    if let Some(v) = value(&sheets, v) {
                        tokens.entry(key.to_string()).or_insert(v);
                    }
                }
            }
            out.insert(format!("{name}.{theme}"), map);
        }
    }
    let mut icons = Vec::new();
    for theme in THEMES {
        let rules = &out[&format!("{}.{theme}", packages[0].0)];
        let arrow = rules
            .iter()
            .find(|(selector, _)| selector.ends_with(".ArrowIcon"))
            .map(|(_, rule)| rule)
            .context("DeveloperFramework ArrowIcon rule")?;
        let path = arrow["Image"]
            .as_str()
            .and_then(|s| s.strip_prefix("rbxasset://"))
            .context("ArrowIcon image")?;
        let tint = arrow["ImageColor3"].as_str().context("ArrowIcon color")?;
        let tint = u32::from_str_radix(&tint[1..], 16)?.to_be_bytes();
        let mut image = image::load_from_memory(&fs::read(root.join("StudioContent").join(path))?)?
            .into_rgba8();
        for p in image.pixels_mut() {
            for (c, t) in p.0.iter_mut().zip(&tint[1..]) {
                *c = (u16::from(*c) * u16::from(*t) / 255) as u8;
            }
        }
        let mut png = std::io::Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png)?;
        icons.push((
            format!("ui_icons/DeveloperFramework/{theme}/ArrowIcon.png"),
            png.into_inner(),
        ));
    }
    Ok((out, icons))
}
