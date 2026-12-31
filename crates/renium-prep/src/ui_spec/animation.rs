//! AnimationClipEditor resources are normally removed along with the built-in plugins.
use super::*;
use serde_json::{Value, json};

type Rgb = [f64; 3];

/// The DeveloperFramework modules a plugin's StyleKey colors resolve through.
struct Framework {
    /// ColorSystem: category, then index, to a path into `palette`.
    system: rbx::Table,
    /// The design tokens ColorSystem indexes.
    palette: V,
    /// Style.Colors names to ColorSystem entries.
    colors: rbx::Table,
    /// `Foundation{theme}()` of the theme being resolved.
    foundation: V,
}

impl Framework {
    fn load(scripts: &BTreeMap<String, Vec<u8>>) -> Result<Self> {
        let eval = |suffix: &str| -> Result<V> { Ok(module(scripts, suffix)?.eval()) };
        let style = "/DeveloperFramework/Style";
        // ColorSystem indexes the Dark tokens of the design foundations DeveloperFramework links.
        let link = eval("/_Index/DeveloperFramework/RbxDesignFoundations")?;
        let package = match args(&link, "require").as_deref() {
            Some([V::Path(p)]) => p
                .split_once("_Index.")
                .and_then(|(_, p)| p.strip_suffix(".RbxDesignFoundations"))
                .map(str::to_owned),
            _ => None,
        }
        .context("DeveloperFramework design foundations")?;
        let palette = module(
            scripts,
            &format!("/_Index/{package}/RbxDesignFoundations/tokens/Dark"),
        )?;
        Ok(Framework {
            system: table(&eval(&format!("{style}/ColorSystem"))?).context("ColorSystem")?,
            palette: palette
                .closure(&palette.eval())
                .context("Dark tokens body")?,
            colors: table(&eval(&format!("{style}/Colors"))?).context("Colors")?,
            foundation: V::Nil,
        })
    }

    fn walk(root: &V, path: &str) -> Option<V> {
        path.split('.')
            .try_fold(root.clone(), |v, key| table(&v)?.borrow().get(key).cloned())
    }

    fn number(&self, v: &V) -> Option<f64> {
        match v {
            V::Num(n) => Some(*n),
            V::Path(p) => self.number(&Self::walk(&self.foundation, p)?),
            _ => None,
        }
    }

    fn system(&self, category: &str, index: &str) -> Option<V> {
        let t = table(self.system.borrow().get(category)?)?;
        let t = t.borrow();
        t.get(index)
            .or_else(|| t.items.get(index.parse::<usize>().ok()?.checked_sub(1)?))
            .cloned()
    }

    fn color(&self, v: &V) -> Option<Rgb> {
        let lerp = |a: Rgb, b: Rgb, t: f64| [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t);
        match v {
            V::Call(f, a) => match (f.rsplit(['.', ':']).next()?, &a[..]) {
                ("fromRGB", [r, g, b]) => {
                    Some([r, g, b].map(|c| self.number(c).unwrap_or(0.) / 255.))
                }
                ("new", [r, g, b]) => Some([r, g, b].map(|c| self.number(c).unwrap_or(0.))),
                ("fromHex", [V::Str(h)]) => {
                    let h = u32::from_str_radix(h.trim_start_matches('#'), 16).ok()?;
                    Some([16, 8, 0].map(|s| (h >> s & 255) as f64 / 255.))
                }
                ("lighter", [c, t]) => Some(lerp(self.color(c)?, [1.; 3], self.number(t)?)),
                ("darker", [c, t]) => Some(lerp(self.color(c)?, [0.; 3], self.number(t)?)),
                ("Lerp", [c, d, t]) => Some(lerp(self.color(c)?, self.color(d)?, self.number(t)?)),
                _ => None,
            },
            // `Gray[80]` is ColorSystem, `Color.Shift.Shift_200.Color3` a Foundation token,
            // and a bare name one of Style.Colors.
            V::Path(p) => {
                if let Some((category, index)) = p.strip_suffix(']').and_then(|p| p.split_once('['))
                {
                    let V::Path(token) = self.system(category.rsplit('.').next()?, index)? else {
                        return None;
                    };
                    return self.color(&Self::walk(&self.palette, &token)?);
                }
                match Self::walk(&self.foundation, p) {
                    Some(v) => self.color(&v),
                    None => self.color(self.colors.borrow().get(p.rsplit('.').next()?)?),
                }
            }
            _ => None,
        }
    }
}

/// A plugin's DeveloperFramework theme. `colors` maps StyleKeys by theme, as
/// `StudioTheme.new(dark, light)` resolves them: getStudioColorClassTheme, the Dark or Light theme
/// over it, then the plugin's overrides snapped to the color system by getClosestColorSystemColor.
/// `styles` is the plugin's style table holding `marker`, with StyleKeys by name and literal
/// colors as hex.
pub(super) fn framework_theme(
    scripts: &BTreeMap<String, Vec<u8>>,
    plugin_theme: &str,
    marker: &str,
) -> Result<Value> {
    let eval = |suffix: &str| -> Result<V> { Ok(module(scripts, suffix)?.eval()) };
    let closure = |suffix: &str| -> Result<V> {
        let m = module(scripts, suffix)?;
        m.closure(&m.eval())
            .with_context(|| format!("{suffix} body"))
    };
    let style = "/DeveloperFramework/Style";
    let mut fw = Framework::load(scripts)?;

    // getClosestColorSystemColor: exact matches of deprecated and migrated colors first, then
    // the nearest color outside Turquoise.
    // Color3:ToHex, lower case like the migration keys.
    let bytes = |c: Rgb| c.map(|v| (v * 255.).round() as u8);
    let to_hex = |c: Rgb| {
        let [r, g, b] = bytes(c);
        format!("{r:02x}{g:02x}{b:02x}")
    };
    let mut exact = BTreeMap::new();
    let deprecated = table(&eval("/ColorSystem/ColorSystem_Deprecated")?).context("deprecated")?;
    for (category, shades) in &deprecated.borrow().fields {
        let shades = table(shades).context("deprecated shades")?;
        let shades = shades.borrow();
        let indexed = (1..).map(|i: usize| i.to_string()).zip(&shades.items);
        for (index, old) in shades
            .fields
            .iter()
            .map(|(k, v)| (k.to_string(), v))
            .chain(indexed)
        {
            if let (Some(old), Some(new)) = (
                fw.color(old),
                fw.color(&V::Path(format!("{category}[{index}]").into())),
            ) {
                exact.insert(to_hex(old), new);
            }
        }
    }
    for t in module(scripts, &format!("{style}/getClosestColorSystemColor"))?.tables() {
        let t = t.borrow();
        if !t.fields.is_empty()
            && t.fields
                .iter()
                .all(|(_, v)| table(v).is_some_and(|e| e.borrow().get("category").is_some()))
        {
            for (hex, entry) in &t.fields {
                let color = table(entry).and_then(|e| fw.color(e.borrow().get("color")?));
                exact.insert(hex.to_string(), color.context("migrated color")?);
            }
        }
    }
    let mut nearest = Vec::new();
    for (category, shades) in &fw.system.borrow().fields {
        if &**category != "Turquoise" {
            let shades = table(shades).context("ColorSystem shades")?;
            nearest.extend(shades.borrow().fields.iter().map(|f| f.1.clone()));
            nearest.extend(shades.borrow().items.iter().cloned());
        }
    }
    let nearest: Vec<Rgb> = nearest
        .iter()
        .filter_map(|v| match v {
            V::Path(token) => fw.color(&Framework::walk(&fw.palette, token)?),
            _ => None,
        })
        .collect();
    let snap = |c: Rgb| {
        exact.get(&to_hex(c)).copied().unwrap_or_else(|| {
            let distance = |s: &Rgb| (0..3).map(|i| (s[i] - c[i]).powi(2)).sum::<f64>();
            *nearest
                .iter()
                .min_by(|a, b| distance(a).total_cmp(&distance(b)))
                .unwrap_or(&c)
        })
    };

    let classes = eval(&format!("{style}/ColorSystem/StudioColorClasses"))?;
    let class_keys = module(
        scripts,
        &format!("{style}/ColorSystem/getStudioColorClassTheme"),
    )?
    .tables()
    .into_iter()
    .find(|t| t.borrow().get("MainText").is_some())
    .context("getStudioColorClassTheme")?;
    let mut overrides = BTreeMap::new();
    module(scripts, plugin_theme)?.visit_calls(true, |name, a| {
        if let (true, [V::Path(base), V::Tab(t)]) = (name.ends_with("Dictionary.join"), a)
            && let Some(theme) = base
                .rsplit('.')
                .next()
                .and_then(|t| t.strip_suffix("Theme"))
        {
            overrides.insert(theme.to_owned(), t.clone());
        }
    });
    let hex = |c: Rgb| {
        let [r, g, b] = bytes(c);
        json!(hex(r, g, b, 255))
    };
    let mut out = serde_json::Map::new();
    for theme in THEMES {
        fw.foundation = closure(&format!("{style}/Themes/Foundation{theme}"))?;
        let mut colors = BTreeMap::new();
        for (key, path) in &class_keys.borrow().fields {
            if let V::Path(path) = path
                && let Some(c) = Framework::walk(&classes, path.trim_end_matches("[?]"))
                    .and_then(|v| fw.color(table(&v)?.borrow().get(theme)?))
            {
                colors.insert(key.to_string(), c);
            }
        }
        let base = table(&eval(&format!("{style}/Themes/{theme}Theme"))?).context("base theme")?;
        for (key, v) in &base.borrow().fields {
            if let Some(c) = fw.color(v) {
                colors.insert(key.rsplit('.').next().unwrap_or(key).to_owned(), c);
            }
        }
        let plugin = overrides
            .get(theme)
            .with_context(|| format!("{plugin_theme} {theme}"))?;
        for (key, v) in &plugin.borrow().fields {
            if let Some(c) = fw.color(v) {
                colors.insert(key.rsplit('.').next().unwrap_or(key).to_owned(), snap(c));
            }
        }
        let colors = colors.into_iter().map(|(k, c)| (k, hex(c)));
        out.insert(theme.into(), colors.collect());
    }
    fn export(fw: &Framework, hex: &dyn Fn(Rgb) -> Value, v: &V) -> Value {
        match v {
            V::Num(n) => json!(n),
            V::Bool(b) => json!(b),
            V::Str(s) => json!(&**s),
            V::Path(p) if p.contains("StyleKey.") || p.starts_with("Enum.") => {
                json!(p.rsplit('.').next())
            }
            V::Tab(t) => Value::Object(
                t.borrow()
                    .fields
                    .iter()
                    .map(|(k, v)| (k.to_string(), export(fw, hex, v)))
                    .filter(|(_, v)| !v.is_null())
                    .collect(),
            ),
            V::Path(p) if !p.contains("Colors.") => Value::Null,
            _ => fw.color(v).map_or(Value::Null, hex),
        }
    }
    let styles = module(scripts, plugin_theme)?
        .tables()
        .into_iter()
        .find(|t| t.borrow().get(marker).is_some())
        .with_context(|| format!("{plugin_theme} styles"))?;
    Ok(json!({"colors": out, "styles": export(&fw, &hex, &V::Tab(styles))}))
}

/// A DeveloperFramework Styling theme token that names a StudioPalette colour (`$Gray90`), as
/// the hex its style sheet paints for Dark and Light.
pub(super) fn styling_color(
    scripts: &BTreeMap<String, Vec<u8>>,
    name: &str,
) -> Result<[String; 2]> {
    let fw = Framework::load(scripts)?;
    let snap = super::palette::Palette::load(scripts)?;
    let eval = |suffix: &str| -> Result<rbx::Table> {
        table(&module(scripts, suffix)?.eval()).with_context(|| suffix.to_owned())
    };
    let palette = eval("/DeveloperFramework/Styling/StudioPalette")?;
    let mut out = [String::new(), String::new()];
    for (slot, theme) in out.iter_mut().zip(THEMES) {
        let tokens = eval(&format!("/DeveloperFramework/Styling/{theme}ThemeTokens"))?;
        let entry = match tokens.borrow().get(name) {
            Some(V::Str(s)) => s
                .strip_prefix('$')
                .and_then(|s| palette.borrow().get(s).cloned()),
            _ => None,
        };
        let color = entry.and_then(|v| fw.color(&v));
        let [r, g, b] = color.with_context(|| format!("{theme} {name}"))?;
        let byte = |c: f64| (c * 255.).round() as u8;
        *slot = snap.snap(&hex(byte(r), byte(g), byte(b), 255))?;
    }
    Ok(out)
}

pub(super) fn extract(
    root: &Path,
    entries: &[Entry],
    settings: [&Value; 2],
    files: &mut BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    let model = entries
        .iter()
        .find(|e| {
            e.path.starts_with("BuiltInPlugins/") && e.path.ends_with("/AnimationClipEditor.rbxm")
        })
        .context("AnimationClipEditor.rbxm")?;
    let scripts = rbx::strings(&fs::read(root.join(&model.path))?)?;
    let source = scripts
        .get("AnimationClipEditor/Src/Resources/SourceStrings")
        .context("AnimationClipEditor strings")?;
    let labels: BTreeMap<_, _> = serde_json::from_slice::<Vec<Value>>(source)?
        .into_iter()
        .filter_map(|v| {
            Some((
                v["key"]
                    .as_str()?
                    .strip_prefix("Studio.AnimationClipEditor.")?
                    .to_owned(),
                v["source"].clone(),
            ))
        })
        .collect();
    let mut constants = BTreeMap::new();
    let mut facs = BTreeMap::new();
    for t in module(&scripts, "/Src/Util/Constants")?.tables() {
        let t = t.borrow();
        if t.get("TICK_FREQUENCY").is_some() {
            if let Some(regions) = t.get("FacsControlToRegionMap").and_then(table) {
                for (control, region) in &regions.borrow().fields {
                    if let V::Str(region) = region {
                        facs.insert(control.to_string(), region.to_string());
                    }
                }
            }
            for (field, value) in &t.fields {
                if let V::Num(n) = value {
                    constants.insert(field.to_string(), *n);
                // Sizes, read the way the plugin does: NAME.X.Offset or NAME.X.
                } else if let V::Call(f, args) = value
                    && matches!(&**f, "UDim2.fromOffset" | "Vector2.new")
                    && let [V::Num(x), V::Num(y)] = &**args
                {
                    constants.insert(format!("{field}.X"), *x);
                    constants.insert(format!("{field}.Y"), *y);
                }
            }
        }
    }
    // FaceControlsMapping's sliders. Two controls share one where Constants groups them, and the
    // second has none of its own.
    let mut pairs = BTreeMap::new();
    for t in module(&scripts, "/Src/Util/Constants")?.tables() {
        if let Some(group) = t.borrow().get("sliderGroup").and_then(table)
            && let [V::Str(a), V::Str(b)] = &*group.borrow().items
        {
            pairs.insert(a.to_string(), b.to_string());
        }
    }
    let mut sliders = BTreeMap::new();
    let mapping = "/Src/Components/FaceControlsEditor/FaceControlsEditorWindow/FaceControlsMapping";
    for t in module(&scripts, mapping)?.tables() {
        for (name, info) in &t.borrow().fields {
            let Some(info) = table(info) else { continue };
            let info = info.borrow();
            let number = |key: &str| match info.get(key) {
                Some(V::Num(n)) => Some(*n),
                _ => None,
            };
            if let (Some(V::Call(_, at)), Some(turn)) = (info.get("position"), number("rotation"))
                && let [V::Num(x), V::Num(y)] = &**at
                && !pairs.values().any(|b| **b == **name)
            {
                sliders.insert(
                    name.to_string(),
                    json!({"at":[x, y], "turn":turn, "width":number("customWidth").unwrap_or(43.),
                        "pair":pairs.get(&**name)}),
                );
            }
        }
    }
    ensure!(
        pairs.len() == 5 && sliders.len() == 41,
        "Face Controls Editor: {} pairs, {} sliders",
        pairs.len(),
        sliders.len()
    );
    // Src/Flags/getFFlag<Name>: game:GetFastFlag of Name, suffixed with its
    // SetFlagVersion; Studio's fetched settings, else DefineFastFlag's false.
    let mut flags = BTreeMap::new();
    for (path, source) in &scripts {
        let Some((_, name)) = path.split_once("/Src/Flags/getFFlag") else {
            continue;
        };
        if path.contains("/Packages/") || name.contains('/') {
            continue;
        }
        let mut key = name.to_owned();
        for call in rbx::load(source)?.all_calls("game:SetFlagVersion") {
            if let V::Call(_, args) = call
                && let [_, V::Str(flag), V::Num(version)] = &*args
                && **flag == *name
            {
                key = format!("{name}{version}");
            }
        }
        let value = settings.iter().find_map(|s| {
            let v = &s[format!("FFlag{key}")];
            v.as_bool()
                .or_else(|| v.as_str()?.to_ascii_lowercase().parse().ok())
        });
        flags.insert(name.to_owned(), value.unwrap_or_default());
    }
    let mut icons = BTreeMap::new();
    for t in module(&scripts, "/Src/Util/Theme")?.tables() {
        for (field, value) in &t.borrow().fields {
            if let V::Str(path) = value
                && path.starts_with("rbxasset://textures/AnimationEditor/")
            {
                icons.insert(field.to_string(), path.to_string());
            }
        }
    }
    ensure!(
        constants.contains_key("TICK_FREQUENCY") && icons.contains_key("play"),
        "missing AnimationClipEditor resources"
    );
    for png in fs::read_dir(root.join("StudioContent/textures/AnimationEditor"))? {
        let path = png?.path();
        if path.extension().is_some_and(|ext| ext == "png") {
            files.insert(
                format!(
                    "content/textures/AnimationEditor/{}",
                    path.file_name().unwrap().to_string_lossy()
                ),
                fs::read(path)?,
            );
        }
    }
    let theme = framework_theme(&scripts, "/Src/Util/Theme", "trackTheme")?;
    // Studio-only textures the styles name, e.g. StudioToolbox's track arrows; the release
    // content folder ships the rest.
    fn assets<'a>(v: &'a Value, out: &mut Vec<&'a str>) {
        match v {
            Value::String(s) => out.extend(s.strip_prefix("rbxasset://")),
            Value::Object(m) => m.values().for_each(|v| assets(v, out)),
            _ => {}
        }
    }
    let mut paths = Vec::new();
    assets(&theme["styles"], &mut paths);
    for path in paths {
        let asset = root.join("StudioContent").join(path);
        if asset.is_file() && !root.join("content").join(path).is_file() {
            files.insert(format!("content/{path}"), fs::read(asset)?);
        }
    }
    // MakePluginActions sets each PluginAction's defaultShortcut.
    let shortcuts: BTreeMap<_, _> = module(&scripts, "/Src/Util/MakePluginActions")?
        .nested_strings("defaultShortcut")
        .into_iter()
        .map(|(id, keys)| (id.to_string(), keys.to_string()))
        .collect();
    ensure!(
        shortcuts.contains_key("TogglePlay"),
        "MakePluginActions shortcuts"
    );
    files.insert(
        "animation.json".into(),
        serde_json::to_vec(&json!({
            "labels":labels, "icons":icons, "constants":constants, "theme":theme, "facs":facs,
            "sliders":sliders,
            "shortcuts":shortcuts, "flags":flags,
        }))?,
    );
    Ok(())
}
