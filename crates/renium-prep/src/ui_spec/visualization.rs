//! The 3D view's Visualization Modes popup (VisualizationModes.rbxm): the plugin's popup design,
//! its camera speed slider constants, its strings and Modes/StudioVisualizationModes, every
//! category with the setting or toggle action each mode is. Model/VisualizationModeCombiner
//! lists categories by lowercase title and a category's modes by SortOrder, then title.
use super::*;

#[derive(Serialize)]
pub(super) struct Spec {
    /// VisualizationModesPlugin's design: Width, HeaderHeight, MaxHeight, InnerPadding.
    design: BTreeMap<String, f64>,
    /// Util/Transformations/CameraSlider/cameraSliderConstants.
    camera: BTreeMap<String, f64>,
    categories: Vec<Category>,
    /// Plugin strings by key, e.g. `ViewSection.CameraSpeed`.
    strings: BTreeMap<String, String>,
    /// Categories, modes (`Category.Mode`) and rows listed only while a Flags module reads
    /// true, as `GetEngineFeature/Name` or a fast flag name, `!` when listed while false.
    gates: BTreeMap<String, String>,
    /// The sliders, checkboxes and text boxes of the section modules beside a category's modes.
    controls: BTreeMap<String, Vec<Control>>,
}

/// A labelled control of Components/Sections: a Framework Slider with its input (a number
/// default), a Checkbox (a bool) or a TextInput (a string), on the setting it reads.
#[derive(Serialize)]
struct Control {
    /// The label's plugin string; its tooltip is the same key with `ToolTip`.
    key: String,
    /// `useInstanceSetting(settings().Group, property, default)`: `settings` and the property,
    /// which one group has. None when a plugin component holds the value.
    #[serde(skip_serializing_if = "Option::is_none")]
    setting: Option<[String; 2]>,
    default: serde_json::Value,
    /// The Slider's Min, Max and SnapIncrement.
    #[serde(skip_serializing_if = "Option::is_none")]
    range: Option<[f64; 3]>,
}

/// What StudioVisualizationModes and ViewSectionControls build behind the Flags modules they
/// require, by the module each one names.
const GATES: [(&str, &str); 11] = [
    (
        "DeviceSimulation",
        "getEngineFeatureDeviceSimulatorToolbarHide",
    ),
    (
        "GUI.DeviceEmulation",
        "!getEngineFeatureDeviceSimulatorToolbarHide",
    ),
    (
        "GUI.AutoPlayAnimatedImages",
        "getEngineFeatureStudioAutoPlayAnimatedImagesSetting",
    ),
    (
        "Lighting.AmbientOcclusion",
        "getEngineFeatureStudioVisualizationModesAmbientOcclusion",
    ),
    ("Audio", "getFFlagStudioVisualizationModesShowAudio"),
    (
        "ViewSection.SlimDropdown",
        "getFFlagStudioVisualizationModesSlimDropdown",
    ),
    ("ViewSection.SlimTint", "getEngineFeatureSlimDebugTint"),
    // Without it the Rendering Mode row reads no value and selects nothing.
    (
        "ViewSection.RenderingMode",
        "getFFlagStudioRenderingSettingsViewMode",
    ),
    // The camera speed lock and the narrower slider beside it.
    (
        "ViewSection.Lock",
        "!getEngineFeatureNewCameraControls_BetaUpdate",
    ),
    // MainView's PhysicsSimulation controls, the collision fidelity entry, which replaces
    // the mode (StudioVisualizationModes builds CollisionFidelity only without the flag).
    (
        "Controls.PhysicsSimulation",
        "getFFlagUseAdornBasedCDDebugVis",
    ),
    (
        "PhysicsSimulation.CollisionFidelity",
        "!getFFlagUseAdornBasedCDDebugVis",
    ),
];

/// Section modules MainView renders beside the category of the same key.
const SECTIONS: [&str; 3] = ["Animation", "PhysicsConstraints", "PhysicsSimulation"];

/// A number, or the literal bound of `math.min(0.1, value)`.
fn bound(v: Option<&V>) -> Option<f64> {
    match v? {
        V::Num(n) => Some(*n),
        V::Call(_, a) => a.iter().find_map(|v| bound(Some(v))),
        _ => None,
    }
}

/// Every control a section module builds, labelled by its own Text or else by the label
/// beside it in its row: the one before it, or for a checkbox the title after it.
fn controls(scripts: &BTreeMap<String, Vec<u8>>, section: &str) -> Result<Vec<Control>> {
    let key = |p: &rbx::Tab| -> Option<String> {
        let a = args(p.get("Text")?, ":getText")?;
        let [.., V::Str(scope), V::Str(key)] = &*a else {
            return None;
        };
        (!key.ends_with("ToolTip")).then(|| format!("{scope}.{key}"))
    };
    // Each built element's own label, and the control it is.
    let mut found: Vec<(Option<String>, bool)> = Vec::new();
    let mut built = Vec::new();
    module(scripts, &format!("/Sections/{section}SectionControls"))?.visit_calls(false, |f, a| {
        let Some(p) = (f == "createElement")
            .then(|| a.get(1).and_then(table))
            .flatten()
        else {
            return;
        };
        let p = p.borrow();
        let range = p
            .get("SnapIncrement")
            .map(|s| [bound(p.get("Min")), bound(p.get("Max")), bound(Some(s))]);
        let value = ["Value", "Checked", "InputText"]
            .iter()
            .find_map(|k| p.get(k));
        let Some(value) = value.filter(|_| range.is_some() || p.get("Value").is_none()) else {
            found.push((key(&p), false));
            return;
        };
        // useInstanceSetting(settings().Group, property, default)
        let (setting, default) = match value {
            V::Call(_, a) => match &a[..] {
                [_, V::Str(prop), default] => (
                    Some(["settings".into(), prop.to_string()]),
                    match default {
                        V::Bool(b) => serde_json::json!(b),
                        V::Num(n) => serde_json::json!(n),
                        V::Str(s) => serde_json::json!(s.as_ref()),
                        _ => serde_json::json!(null),
                    },
                ),
                _ => (None, serde_json::json!(null)),
            },
            _ => (None, serde_json::json!(null)),
        };
        let range = range.and_then(|[a, b, c]| Some([a?, b?, c?]));
        built.push((
            found.len(),
            Control {
                key: String::new(),
                setting,
                default,
                range,
            },
        ));
        found.push((key(&p), true));
    });
    let label = |row: &mut dyn Iterator<Item = &(Option<String>, bool)>| {
        row.take_while(|f| !f.1).find_map(|f| f.0.clone())
    };
    let mut out = Vec::new();
    for (i, mut c) in built {
        let before = || label(&mut found[..i].iter().rev());
        let after = || label(&mut found[i + 1..].iter());
        let near = if c.default.is_boolean() {
            after().or_else(before)
        } else {
            before().or_else(after)
        };
        if let Some(key) = found[i].0.clone().or(near) {
            c.key = key;
            out.push(c);
        }
    }
    ensure!(!out.is_empty(), "VisualizationModes {section} controls");
    Ok(out)
}

#[derive(Serialize)]
struct Category {
    key: String,
    title: String,
    modes: Vec<Mode>,
}

#[derive(Serialize)]
struct Mode {
    key: String,
    title: String,
    tip: String,
    /// `Studio`, `Physics` or a service, and the property the mode reads and writes.
    #[serde(skip_serializing_if = "Option::is_none")]
    setting: Option<[String; 2]>,
    /// The `FeatureId/ActionId` toggle action the mode checks and activates.
    #[serde(skip_serializing_if = "String::is_empty")]
    action: String,
    #[serde(skip)]
    sort: f64,
}

/// The number fields of the first table that has `key`.
fn numbers(chunk: &rbx::Chunk, key: &str) -> Result<BTreeMap<String, f64>> {
    let t = chunk
        .tables()
        .into_iter()
        .find(|t| t.borrow().get(key).is_some())
        .with_context(|| format!("VisualizationModes {key}"))?;
    let t = t.borrow();
    Ok(t.fields
        .iter()
        .filter_map(|(k, v)| match v {
            // Like other UI metrics, a missing number is 0.
            V::Num(n) if *n != 0. => Some((k.to_string(), *n)),
            _ => None,
        })
        .collect())
}

pub(super) fn extract(
    scripts: &BTreeMap<String, Vec<u8>>,
    english: &BTreeMap<String, String>,
) -> Result<Spec> {
    const PREFIX: &str = "Studio.VisualizationModes.";
    let strings: BTreeMap<_, _> = english
        .iter()
        .filter(|(_, v)| !v.is_empty())
        .filter_map(|(k, v)| Some((k.strip_prefix(PREFIX)?.to_owned(), v.clone())))
        .collect();
    // Localization:getText(scope, key) is the plugin string `scope.key`.
    let text = |v: Option<&V>| -> Option<(String, String)> {
        let a = args(v?, ":getText")?;
        let [.., V::Str(scope), V::Str(key)] = &*a else {
            return None;
        };
        let id = format!("{scope}.{key}");
        Some((key.to_string(), strings.get(&id)?.clone()))
    };
    let mode = |key: &str, p: &rbx::Tab| -> Option<Mode> {
        let ((_, title), (_, tip)) = (text(p.get("Title"))?, text(p.get("ToolTip"))?);
        // A service is GetService's last argument. Anything else is one of the module's
        // `settings()` groups (`settings().Physics`, the `Studio` upvalue): `settings` names
        // the group that has the property.
        let setting = match (p.get("Setting"), p.get("Property")) {
            (Some(V::Call(f, a)), Some(V::Str(prop))) if f.ends_with(":GetService") => {
                match a.last() {
                    Some(V::Str(service)) => Some([service.to_string(), prop.to_string()]),
                    _ => None,
                }
            }
            (_, Some(V::Str(prop))) => Some(["settings".into(), prop.to_string()]),
            _ => None,
        };
        let action = match (p.get("FeatureId"), p.get("ActionId")) {
            (Some(V::Str(f)), Some(V::Str(a))) => format!("{f}/{a}"),
            _ => String::new(),
        };
        let sort = match p.get("SortOrder") {
            Some(V::Num(n)) => *n,
            _ => 0.,
        };
        Some(Mode {
            key: key.to_owned(),
            title,
            tip,
            setting,
            action,
            sort,
        })
    };
    // A mode built behind a flag reads as nil in its category: find its own constructor.
    let mut built = BTreeMap::new();
    let mut found = Vec::new();
    module(scripts, "/Src/Modes/StudioVisualizationModes")?.visit_calls(false, |name, a| {
        match (name, a) {
            ("createElement", [V::Nil, props]) => {
                if let Some(p) = table(props) {
                    let title = text(p.borrow().get("Title"));
                    if let Some((key, _)) = title {
                        built.entry(key).or_insert(p);
                    }
                }
            }
            ("createElement", [V::Str(kind), props, children])
                if &**kind == "VisualizationModeCategory" =>
            {
                found.extend(table(props).zip(table(children)));
            }
            _ => {}
        }
    });
    let mut categories = Vec::<Category>::new();
    for (props, children) in found {
        let Some((key, title)) = text(props.borrow().get("Title")) else {
            continue;
        };
        if categories.iter().any(|c| c.key == key) {
            continue;
        }
        let mut modes: Vec<Mode> = children
            .borrow()
            .fields
            .iter()
            .filter_map(|(name, v)| {
                let p = match args(v, "createElement").and_then(|a| table(a.get(1)?)) {
                    Some(p) => p,
                    None => built.get(&**name)?.clone(),
                };
                mode(name, &p.borrow())
            })
            .collect();
        modes.sort_by(|a, b| {
            a.sort
                .total_cmp(&b.sort)
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
        });
        categories.push(Category { key, title, modes });
    }
    ensure!(categories.len() > 5, "VisualizationModes categories");
    categories.sort_by_key(|c| c.title.to_lowercase());
    Ok(Spec {
        design: numbers(
            &module(scripts, "/Src/VisualizationModesPlugin")?,
            "HeaderHeight",
        )?,
        camera: numbers(
            &module(scripts, "/CameraSlider/cameraSliderConstants")?,
            "CAMERA_SPEED_MAX",
        )?,
        categories,
        strings,
        gates: GATES
            .iter()
            .map(|&(at, gate)| {
                let name = gate.trim_start_matches('!');
                let mut flag = None;
                module(scripts, &format!("/Src/Flags/{name}"))?.visit_calls(false, |f, a| {
                    if let (true, Some(V::Str(n))) = (f.ends_with(":GetEngineFeature"), a.last()) {
                        flag = Some(format!("GetEngineFeature/{n}"));
                    } else if let (true, Some(V::Str(n))) = (f.ends_with(":GetFastFlag"), a.last())
                    {
                        flag.get_or_insert(n.to_string());
                    }
                });
                let flag = flag.with_context(|| format!("VisualizationModes {name}"))?;
                let not = if gate.starts_with('!') { "!" } else { "" };
                Ok((at.to_owned(), format!("{not}{flag}")))
            })
            .collect::<Result<_>>()?,
        controls: SECTIONS
            .iter()
            .map(|&s| Ok((s.to_owned(), controls(scripts, s)?)))
            .collect::<Result<_>>()?,
    })
}
