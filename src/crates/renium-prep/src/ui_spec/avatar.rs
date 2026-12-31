//! For AvatarSettings.rbxm, keep the two style sheets' images and the ordered
//! preview outfits. These declarations are data, never loaded as plugin code.
use super::*;
use serde_json::{Value, json};

fn data(v: &V) -> Value {
    match v {
        V::Num(n) => json!(n),
        V::Bool(b) => json!(b),
        V::Str(s) => json!(&**s),
        V::Path(s) => json!(s.rsplit('.').next()),
        V::Tab(t) => {
            let t = t.borrow();
            if t.items.is_empty() {
                Value::Object(
                    t.fields
                        .iter()
                        .map(|(k, v)| (k.to_string(), data(v)))
                        .collect(),
                )
            } else {
                Value::Array(t.items.iter().map(data).collect())
            }
        }
        _ => Value::Null,
    }
}

/// The module's root table: its return value, or for a theme constructor
/// (`FoundationDark(1)`) the table holding `Color` beside a `*Mode` set.
fn root(chunk: &rbx::Chunk) -> Option<rbx::Table> {
    table(&chunk.eval()).or_else(|| {
        chunk.tables().into_iter().find(|t| {
            let t = t.borrow();
            t.get("Color").is_some() && t.fields.iter().any(|(k, _)| k.ends_with("Mode"))
        })
    })
}

/// The keys of an evaluator path such as `ColorSystem.White[0]`.
fn keys(path: &str) -> impl Iterator<Item = &str> {
    path.split(['.', '[']).map(|k| k.trim_end_matches(']'))
}

fn walk(mut v: V, path: &str) -> V {
    for key in keys(path) {
        let Some(t) = table(&v) else { return V::Nil };
        v = t.borrow().get(key).cloned().unwrap_or_else(|| {
            key.parse::<usize>()
                .ok()
                .and_then(|n| t.borrow().items.get(n.wrapping_sub(1)).cloned())
                .unwrap_or_default()
        });
    }
    v
}

/// DevFramework's styling tokens down to Foundation's colors: `$Name` through
/// the plugin and framework token tables, ColorSystem ramps and blendColors.
pub(super) struct Tokens {
    theme: &'static str,
    names: Vec<rbx::Table>,
    /// StudioColorClasses: per-theme values that getStudioColorClassTheme picks.
    classes: rbx::Table,
    system: rbx::Table,
    /// Foundation themes for the token tables and for ColorSystem.
    foundation: [rbx::Table; 2],
    depth: std::cell::Cell<u8>,
}

impl Tokens {
    pub(super) fn rgba(&self, v: &V, system: bool) -> Option<[f64; 4]> {
        // Aliases such as `[StyleKey.X] = Colors.X` can refer back to themselves.
        let depth = self.depth.get();
        if depth > 16 {
            return None;
        }
        self.depth.set(depth + 1);
        let color = self.color(v, system);
        self.depth.set(depth);
        color
    }

    fn color(&self, v: &V, system: bool) -> Option<[f64; 4]> {
        let n = |v: Option<&V>| match v {
            Some(V::Num(n)) => Some(*n),
            _ => None,
        };
        match v {
            V::Str(s) => {
                if let Some(name) = s.strip_prefix('$') {
                    let v = self
                        .names
                        .iter()
                        .find_map(|t| t.borrow().get(name).cloned())?;
                    self.rgba(&v, false)
                } else {
                    None
                }
            }
            V::Path(p) => {
                // A StyleKey field of a required module, e.g. `StyleKey.MainText`.
                if let Some(v) = self.names.iter().find_map(|t| t.borrow().get(p).cloned()) {
                    return self.rgba(&v, false);
                }
                if let Some(class) = p.strip_suffix("[?]") {
                    let path = format!("{class}.{}", self.theme);
                    return self.rgba(&walk(V::Tab(self.classes.clone()), &path), false);
                }
                let head = keys(p).next()?;
                if self.system.borrow().get(head).is_some() {
                    self.rgba(&walk(V::Tab(self.system.clone()), p), true)
                } else {
                    let base = V::Tab(self.foundation[usize::from(system)].clone());
                    self.rgba(&walk(base, p), system)
                }
            }
            V::Tab(t) => {
                let t = t.borrow();
                let [r, g, b, _] = self.rgba(t.get("Color3")?, system)?;
                Some([r, g, b, 1. - n(t.get("Transparency")).unwrap_or(0.)])
            }
            V::Call(f, a) if f.ends_with("Color3.fromRGB") || f.ends_with("Color3.new") => {
                let s = if f.ends_with("fromRGB") { 255. } else { 1. };
                Some([n(a.first())? / s, n(a.get(1))? / s, n(a.get(2))? / s, 1.])
            }
            V::Call(f, a) if f.ends_with("Color3.fromHex") => {
                let V::Str(h) = a.first()? else { return None };
                let c = u32::from_str_radix(h.trim_start_matches('#'), 16).ok()?;
                Some([16, 8, 0].map(|s| f64::from((c >> s) & 255) / 255.))
                    .map(|[r, g, b]| [r, g, b, 1.])
            }
            // Colors.lighter and Colors.darker lerp toward white or black.
            V::Call(f, a) if f.ends_with("lighter") || f.ends_with("darker") => {
                let c = self.rgba(a.first()?, system)?;
                let t = n(a.get(1))?;
                let to = if f.ends_with("lighter") { 1. } else { 0. };
                Some([0, 1, 2].map(|i| c[i] + (to - c[i]) * t)).map(|[r, g, b]| [r, g, b, 1.])
            }
            // Color3:Lerp(goal, alpha), alpha possibly a Foundation Transparency.
            V::Call(f, a) if f.ends_with(":Lerp") || f.ends_with(":lerp") => {
                let from = self.rgba(a.first()?, system)?;
                let goal = self.rgba(a.get(1)?, system)?;
                let t = match a.get(2)? {
                    V::Num(t) => *t,
                    V::Path(p) => {
                        match walk(V::Tab(self.foundation[usize::from(system)].clone()), p) {
                            V::Num(t) => t,
                            _ => return None,
                        }
                    }
                    _ => return None,
                };
                Some([0, 1, 2].map(|i| from[i] + (goal[i] - from[i]) * t))
                    .map(|[r, g, b]| [r, g, b, 1.])
            }
            // Foundation.Utility.blendColors(base, overlay).Color3
            V::Call(f, a) if f.ends_with("blendColors") => {
                let [base, over] = [a.first()?, a.get(1)?].map(|v| self.rgba(v, system));
                let (base, over) = (base?, over?);
                let (top, under) = (over[3], base[3]);
                if top == 1. || under == 0. {
                    return Some([over[0], over[1], over[2], 1.]);
                }
                if top == 0. {
                    return Some([base[0], base[1], base[2], 1.]);
                }
                let total = top + under * (1. - top);
                let mix = |i: usize| (over[i] * top + base[i] * under * (1. - top)) / total;
                Some([mix(0), mix(1), mix(2), 1.])
            }
            _ => None,
        }
    }
}

/// The plugin's, DevFramework's and the theme's StyleKey tables, in lookup order.
pub(super) fn tokens(
    scripts: &BTreeMap<String, Vec<u8>>,
    theme: &'static str,
    style: &rbx::Chunk,
) -> Result<Tokens> {
    let load = |suffix: &str| -> Result<rbx::Table> {
        root(&module(scripts, suffix)?).with_context(|| format!("{suffix} table"))
    };
    let framework = "/DeveloperFramework/Style";
    let system = module(scripts, &format!("{framework}/ColorSystem"))?;
    let mut base = "Dark";
    system.visit_calls(false, |name, args| {
        if let ("require", [V::Path(p)]) = (name, args)
            && p.ends_with("FoundationLight")
        {
            base = "Light";
        }
    });
    let classes = format!("{framework}/ColorSystem/StudioColorClasses");
    Ok(Tokens {
        theme,
        classes: load(&classes)?,
        names: style
            .tables()
            .into_iter()
            .chain([
                load(&format!("/DeveloperFramework/Styling/{theme}ThemeTokens"))?,
                load("/DeveloperFramework/Styling/StudioPalette")?,
            ])
            // StyleKeys: the theme's own, then getStudioColorClassTheme's, then
            // the Colors aliases the theme refers to.
            .chain(module(scripts, &format!("{framework}/Themes/{theme}Theme"))?.tables())
            .chain(
                module(
                    scripts,
                    &format!("{framework}/ColorSystem/getStudioColorClassTheme"),
                )?
                .tables(),
            )
            .chain([load(&format!("{framework}/Colors"))?])
            .collect(),
        system: root(&system).context("ColorSystem table")?,
        foundation: [theme, base]
            .map(|t| load(&format!("{framework}/Themes/Foundation{t}")))
            .into_iter()
            .collect::<Result<Vec<_>>>()?
            .try_into()
            .ok()
            .context("foundation themes")?,
        depth: Default::default(),
    })
}

fn hex_rgba([r, g, b, a]: [f64; 4]) -> String {
    let [r, g, b, a] = [r, g, b, a].map(|x| (x.clamp(0., 1.) * 255.).round() as u8);
    hex(r, g, b, a)
}

/// Every color token and style key in the theme as `#RRGGBB[AA]`.
fn colors(tokens: &Tokens, theme: &str) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for t in &tokens.names {
        for (key, value) in &t.borrow().fields {
            if let Some(c) = tokens.rgba(value, false) {
                let key = key.trim_start_matches("StyleKey.");
                out.entry(key.to_owned()).or_insert_with(|| hex_rgba(c));
            }
        }
    }
    ensure!(
        out.contains_key("ForegroundContrast"),
        "no {theme} style tokens"
    );
    Ok(out)
}

/// Fields of a style table or of `Dash.join(base, overrides)`, later ones winning.
fn fields(v: &V) -> BTreeMap<String, V> {
    let mut out = BTreeMap::new();
    match v {
        V::Tab(t) => {
            for (k, v) in &t.borrow().fields {
                out.insert(k.to_string(), v.clone());
            }
        }
        V::Call(_, args) => args.iter().for_each(|a| out.extend(fields(a))),
        _ => {}
    }
    out
}

pub(super) fn extract(
    root: &Path,
    scripts: &BTreeMap<String, Vec<u8>>,
    files: &mut BTreeMap<String, Vec<u8>>,
) -> Result<BTreeMap<String, f64>> {
    let mut metrics = BTreeMap::new();
    let constants = module(scripts, "/Src/Util/Constants")?.eval();
    let constants = table(&constants).context("AvatarSettings constants")?;
    for (key, value) in &constants.borrow().fields {
        if let V::Num(n) = value
            && *n > 0.
        {
            metrics.insert(key.to_string(), *n);
        }
    }
    let limits = constants
        .borrow()
        .get("CUSTOM_BUILD_PERCENT_LIMITS")
        .and_then(table)
        .context("custom build percentage ranges")?;
    for (field, range) in &limits.borrow().fields {
        let part = field.trim_start_matches("bodyBuildCustom");
        for (bound, value) in &table(range).context("custom build range")?.borrow().fields {
            // UI metrics omit zeroes. A missing lower bound is zero percent.
            if let V::Num(n) = value
                && *n != 0.
            {
                metrics.insert(format!("Build{part}.{bound}"), *n);
            }
        }
    }
    // Roblox's TextSize is a line height: the regular face's ascent plus
    // descent, in ems (DevFramework's SourceSans, Foundation's BuilderSans).
    let fonts = root.join("content/fonts");
    for (key, family) in [
        ("SourceSansLine", "SourceSansPro"),
        ("BuilderSansLine", "BuilderSans"),
    ] {
        let faces: Value =
            serde_json::from_slice(&fs::read(fonts.join(format!("families/{family}.json")))?)?;
        let face = faces["faces"]
            .as_array()
            .and_then(|f| {
                f.iter()
                    .find(|f| f["weight"] == 400 && f["style"] == "normal")
            })
            .and_then(|f| f["assetId"].as_str()?.strip_prefix("rbxasset://fonts/"))
            .with_context(|| format!("{family} regular face"))?;
        let face = fs::read(fonts.join(face))?;
        let face = ttf_parser::Face::parse(&face, 0)?;
        metrics.insert(
            key.into(),
            f64::from(face.ascender() - face.descender()) / f64::from(face.units_per_em()),
        );
    }
    let (mut palette, mut themes) = (BTreeMap::new(), BTreeMap::new());
    for theme in THEMES {
        let style = module(scripts, &format!("/Src/Resources/PluginStyles{theme}Theme"))?;
        let tokens = tokens(scripts, theme, &style)?;
        palette.insert(theme, colors(&tokens, theme)?);
        themes.insert(theme, tokens);
        let tokens = module(
            scripts,
            &format!("/DeveloperFramework/Styling/{theme}ThemeTokens"),
        )?;
        let controls = module(
            scripts,
            &format!("/DeveloperFramework/Style/Themes/{theme}Theme"),
        )?;
        for t in style
            .tables()
            .into_iter()
            .chain(tokens.tables())
            .chain(controls.tables())
        {
            for (key, value) in &t.borrow().fields {
                if let V::Str(uri) = value
                    && let Some(path) = uri.strip_prefix("rbxasset://")
                    && (key.starts_with("PreviewTooltip")
                        || key.starts_with("Preset")
                        || key.ends_with("CategoryImage")
                        || key.ends_with("SidebarImage")
                        || key.ends_with("PresetImage")
                        || matches!(
                            &**key,
                            "AvatarTypeDropdownToggleImage"
                                | "WarningLargeImage"
                                | "ArrowRightImage"
                                | "ArrowDownImage"
                                | "RadioOffImage"
                                | "RadioOnImage"
                        ))
                {
                    let asset = ["content", "StudioContent"]
                        .map(|dir| root.join(dir).join(path))
                        .into_iter()
                        .find(|p| p.is_file())
                        .with_context(|| format!("missing {uri}"))?;
                    files.insert(
                        format!("ui_icons/{theme}/Avatar{key}.png"),
                        fs::read(asset)?,
                    );
                }
            }
        }
    }

    // DevFramework tints these glyphs with ImageColor3 at run time: the Info
    // Alert's icon in its TextColor, the SelectInput arrow in ArrowColor.
    for (name, component, variant, image, tint) in [
        ("AlertInfo", "Alert", "&Info", "Icon", "TextColor"),
        ("SelectArrow", "SelectInput", "", "ArrowImage", "ArrowColor"),
    ] {
        let style = module(
            scripts,
            &format!("/DeveloperFramework/UI/Components/{component}/style"),
        )?;
        let props = style
            .tables()
            .into_iter()
            .find_map(|t| {
                let v = if variant.is_empty() {
                    t.borrow().get(image).is_some().then(|| V::Tab(t.clone()))
                } else {
                    t.borrow().get(variant).cloned()
                }?;
                Some(fields(&v))
            })
            .with_context(|| format!("{component} {variant}{image}"))?;
        let Some(V::Str(uri)) = props.get(image) else {
            bail!("{component} {image}")
        };
        let path = uri.strip_prefix("rbxasset://").context("asset uri")?;
        let file = ["content", "StudioContent"]
            .map(|dir| root.join(dir).join(path))
            .into_iter()
            .find(|p| p.is_file())
            .with_context(|| format!("missing {uri}"))?;
        let image = image::open(file)?.into_rgba8();
        for theme in THEMES {
            let color = props
                .get(tint)
                .and_then(|v| themes[theme].rgba(v, false))
                .with_context(|| format!("{theme} {component} {tint}"))?;
            if let Some(colors) = palette.get_mut(theme) {
                colors.insert(format!("{name}Tint"), hex_rgba(color));
            }
            let mut image = image.clone();
            for pixel in image.pixels_mut() {
                for (value, tint) in pixel.0.iter_mut().zip(color) {
                    *value = (f64::from(*value) * tint).round() as u8;
                }
            }
            let mut png = std::io::Cursor::new(Vec::new());
            image.write_to(&mut png, image::ImageFormat::Png)?;
            files.insert(
                format!("ui_icons/{theme}/Avatar{name}.png"),
                png.into_inner(),
            );
        }
    }
    files.insert("avatar_colors.json".into(), serde_json::to_vec(&palette)?);
    let preview = module(scripts, "/Src/Util/AvatarPreview/AvatarPreviewConstants")?;
    let mut outfits: Vec<_> = preview
        .tables()
        .into_iter()
        .filter(|t| t.borrow().get("outfitId").is_some())
        .map(|t| data(&V::Tab(t)))
        .collect();
    ensure!(!outfits.is_empty(), "no AvatarSettings preview outfits");
    outfits.sort_by_key(|v| v["insertionOrder"].as_f64().map(|n| n as u32));
    files.insert("avatar_preview.json".into(), serde_json::to_vec(&outfits)?);
    let ids = module(scripts, "/Src/Util/AvatarPreview/standardAnimationIds")?;
    let mut packs = serde_json::Map::new();
    for table in ids.tables() {
        for (key, value) in &table.borrow().fields {
            if let Some(mode @ ("StandardR15" | "StandardR6")) = key.rsplit('.').next() {
                packs.insert(mode.to_owned(), data(value));
            }
        }
    }
    ensure!(packs.len() == 2, "missing preview animation packs");
    files.insert("avatar_animations.json".into(), serde_json::to_vec(&packs)?);
    Ok(metrics)
}
