//! AlignmentTool, CollisionGroupsEditor and PathEditor style data: every table that
//! their MakeTheme and Constants modules and the DeveloperFramework control styles
//! they render with build, as plain JSON. Constructors keep their arguments.
use super::*;
use serde_json::{Map, Value, json};

fn data(v: &V) -> Value {
    match v {
        V::Num(n) => json!(n),
        V::Bool(b) => json!(b),
        V::Str(s) | V::Path(s) => json!(&**s),
        V::Call(_, a) => a.iter().map(data).collect(),
        V::Tab(t) => {
            let t = t.borrow();
            let mut map: Map<_, _> = t
                .fields
                .iter()
                .map(|(k, v)| (k.to_string(), data(v)))
                .collect();
            if !t.items.is_empty() {
                map.insert("items".into(), t.items.iter().map(data).collect());
            }
            Value::Object(map)
        }
        _ => Value::Null,
    }
}

pub(super) fn extract(
    find: impl Fn(&str) -> Result<Vec<u8>>,
    shared: &BTreeMap<(String, String), String>,
) -> Result<Value> {
    let mut out = Map::new();
    for (package, modules) in [
        (
            "AlignmentTool",
            &[
                ("align", "AlignmentTool/Src/Resources/MakeTheme"),
                ("align_view", "AlignmentTool/Src/Components/MainView"),
                ("base", "/DeveloperFramework/Style/Themes/BaseTheme"),
                ("checkbox", "/UI/Components/Checkbox/style"),
                ("radio", "/UI/Components/RadioButton/style"),
                ("roundbox", "/UI/Components/RoundBox/style"),
            ][..],
        ),
        (
            "CollisionGroupsEditor",
            &[
                ("groups", "CollisionGroupsEditor/Resources/MakeTheme"),
                ("groups_constants", "CollisionGroupsEditor/Plugin/Constants"),
                ("dialog", "/UI/Components/StyledDialog/style"),
            ],
        ),
        (
            "PathEditor",
            &[
                ("path", "PathEditor/Src/Resources/MakeTheme"),
                ("path_constants", "PathEditor/Src/Resources/Constants"),
                ("tokens_dark", "/DeveloperFramework/Styling/DarkThemeTokens"),
                (
                    "tokens_light",
                    "/DeveloperFramework/Styling/LightThemeTokens",
                ),
            ],
        ),
    ] {
        let scripts = rbx::strings(&find(&format!("/{package}.rbxm"))?)?;
        for (key, path) in modules {
            let tables: Vec<_> = module(&scripts, path)?
                .tables()
                .iter()
                .map(|t| data(&V::Tab(t.clone())))
                .collect();
            ensure!(!tables.is_empty(), "no tables in {path}");
            out.insert(key.to_string(), tables.into());
        }
    }
    // DeveloperFramework Style/ColorSystem maps Gray[10..120] to Extended.Gray_100..1200
    // and Black[0], White[0] to Extended Black_100, White_100.
    let ramp: Map<_, _> = shared
        .iter()
        .filter_map(|((_, key), hex)| {
            let (family, step) = key.rsplit('.').next()?.split_once('_')?;
            let step = step.parse::<u32>().ok()? / 10;
            matches!(family, "Gray" | "Blue" | "Red" | "Black" | "White")
                .then(|| (format!("{family}{step}"), json!(hex)))
        })
        .collect();
    ensure!(ramp.contains_key("Gray110"), "no Foundation gray ramp");
    out.insert("ramp".into(), ramp.into());
    // Style/Themes/{Dark,Light}Theme: ButtonHover is Foundation{theme}(1).Color.Shift.Shift_200
    // lerped toward {theme}Mode.Surface.Surface_100 by Shift_200's transparency.
    let scripts = rbx::strings(&find("/AlignmentTool.rbxm")?)?;
    let mut hover = Map::new();
    for theme in ["Dark", "Light"] {
        let path = format!("/DeveloperFramework/Style/Themes/Foundation{theme}");
        let mode = format!("{theme}Mode");
        let tokens = module(&scripts, &path)?
            .tables()
            .iter()
            .map(|t| data(&V::Tab(t.clone())))
            .find(|t| t.get(&mode).is_some() && t.get("Color").is_some())
            .with_context(|| format!("{path} tokens"))?;
        let shift = &tokens["Color"]["Shift"]["Shift_200"];
        let surface = &tokens[&mode]["Surface"]["Surface_100"]["Color3"];
        let t = shift["Transparency"]
            .as_f64()
            .context("Shift_200 transparency")?;
        let [r, g, b] = [0, 1, 2].map(|i| {
            let (from, to) = (&shift["Color3"][i], &surface[i]);
            let (from, to) = (from.as_f64().unwrap_or(0.), to.as_f64().unwrap_or(0.));
            (from + (to - from) * t).round() as u8
        });
        hover.insert(theme.into(), json!(format!("#{r:02X}{g:02X}{b:02X}")));
    }
    out.insert("button_hover".into(), hover.into());
    Ok(out.into())
}
