//! DeveloperFramework StyleKey colors. A plugin's `Style/Themes/{Dark,Light}Theme` assign
//! each key a ColorSystem palette entry (`Gray[80]`), a `Colors` alias, `lighter`/`darker`
//! of one, or a `Lerp` of RbxDesignFoundations tokens; all resolve to token values.
//!
//! `Framework` reads a plugin's own DeveloperFramework copy, where StudioTheme joins
//! `getStudioColorClassTheme(name)` with `Themes/{Dark,Light}Theme` and their values reach
//! the Foundation token tables through `Style/Colors` and `Style/ColorSystem`; it also
//! flattens component styles to `a.b` keys with numbers, text and enums.
use super::*;
use crate::rbx::{Tab, Table};
use serde_json::Value;

type Tokens = BTreeMap<(String, String), ([u8; 3], f64)>;
pub(super) type Swatches = Vec<(String, Vec<(String, String)>)>;

struct Resolver<'a> {
    theme: &'static str,
    palettes: BTreeMap<String, Table>,
    aliases: Table,
    colors: &'a Tokens,
    shared: &'a Tokens,
}

impl Resolver<'_> {
    fn hex(&self, value: &V) -> Option<String> {
        let [r, g, b] = self
            .color(value)?
            .map(|c| (c.clamp(0., 1.) * 255.).round() as u8);
        Some(hex(r, g, b, 255))
    }

    fn token(&self, path: &str) -> Option<([u8; 3], f64)> {
        let path = path.strip_suffix(".Color3").unwrap_or(path);
        let path = path.strip_suffix(".Transparency").unwrap_or(path);
        let (theme, rest) = if let Some((_, rest)) = path.split_once("Extended.") {
            ("Extended", rest)
        } else if let Some(rest) = path.strip_prefix("DarkMode.") {
            ("Dark", rest)
        } else if let Some(rest) = path.strip_prefix("LightMode.") {
            ("Light", rest)
        } else {
            (self.theme, path.strip_prefix("Color.")?)
        };
        let tokens = if theme == "Extended" {
            self.shared
        } else {
            self.colors
        };
        tokens.get(&(theme.to_owned(), rest.to_owned())).copied()
    }

    fn number(&self, v: &V) -> Option<f64> {
        match v {
            V::Num(n) => Some(*n),
            V::Path(p) if p.ends_with(".Transparency") => Some(self.token(p)?.1),
            _ => None,
        }
    }

    fn color(&self, v: &V) -> Option<[f64; 3]> {
        let lerp = |a: [f64; 3], b: [f64; 3], t: f64| [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t);
        match v {
            V::Path(p) => {
                if let Some((name, index)) = p.strip_suffix(']').and_then(|p| p.split_once('[')) {
                    let palette = self.palettes.get(name)?.borrow();
                    let entry = match index.parse::<usize>().ok()? {
                        0 => palette.get("0").cloned(),
                        i => palette.items.get(i - 1).cloned(),
                    };
                    return self.color(&entry?);
                }
                if let Some(alias) = self.aliases.borrow().get(p) {
                    return self.color(alias);
                }
                self.token(p).map(|(rgb, _)| rgb.map(|c| c as f64 / 255.))
            }
            V::Call(f, args) => match (&**f, &args[..]) {
                ("Color3.fromRGB", [r, g, b]) => {
                    Some([r, g, b].map(|c| self.number(c).unwrap_or(0.) / 255.))
                }
                ("Color3.new", [r, g, b]) => Some([r, g, b].map(|c| self.number(c).unwrap_or(0.))),
                ("lighter" | "darker", [c, t]) => {
                    let target = if &**f == "lighter" { 1. } else { 0. };
                    Some(lerp(self.color(c)?, [target; 3], self.number(t)?))
                }
                // Utility/blendColors: `over` composited onto `base` by their opacities.
                (f, [base, over]) if f.ends_with("blendColors") => {
                    let layer = |v: &V| match v {
                        V::Path(p) => self
                            .token(p)
                            .map(|(c, t)| (c.map(|c| c as f64 / 255.), 1. - t)),
                        _ => None,
                    };
                    let ((c0, a0), (c1, a1)) = (layer(base)?, layer(over)?);
                    let a = a1 + a0 * (1. - a1);
                    Some([0, 1, 2].map(|i| (c1[i] * a1 + c0[i] * a0 * (1. - a1)) / a.max(1e-9)))
                }
                (f, [a, b, t]) if f.ends_with(":Lerp") => {
                    Some(lerp(self.color(a)?, self.color(b)?, self.number(t)?))
                }
                _ => None,
            },
            _ => None,
        }
    }
}

/// `{Dark, Light}` StyleKey name to `#RRGGBB` for the Framework bundled in `scripts`, with
/// the plugin's own `StudioTheme.new(dark, light)` overrides from `theme` applied.
pub(super) fn colors(
    scripts: &BTreeMap<String, Vec<u8>>,
    theme: &str,
    colors: &Tokens,
    shared: &Tokens,
    mut swatches: Option<&mut [Swatches; 2]>,
) -> Result<BTreeMap<&'static str, BTreeMap<String, String>>> {
    let style = "DeveloperFramework/Style/";
    let field_table = |chunk: &rbx::Chunk, field: &str| {
        chunk
            .tables()
            .into_iter()
            .find(|t| t.borrow().get(field).is_some())
            .with_context(|| format!("no Framework table with {field}"))
    };
    let system = module(scripts, &format!("{style}ColorSystem"))?;
    let system = field_table(&system, "Gray")?;
    let palettes: BTreeMap<String, Table> = system
        .borrow()
        .fields
        .iter()
        .filter_map(|(name, v)| match v {
            V::Tab(t) => Some((name.to_string(), t.clone())),
            _ => None,
        })
        .collect();
    let aliases = field_table(&module(scripts, &format!("{style}Colors"))?, "Gray_Light")?;
    // `StudioTheme.new(join(DarkTheme, dark), join(LightTheme, light))`.
    let joined = |v: &V| match v {
        V::Call(_, args) => args.iter().rev().find_map(|v| match v {
            V::Tab(t) => Some(t.clone()),
            _ => None,
        }),
        _ => None,
    };
    let mut overrides = Vec::new();
    // A theme built inside a closure passes the joins as upvalues; take the
    // `join(Themes.DarkTheme | Themes.LightTheme, overrides)` calls themselves then.
    let mut found = [None, None];
    module(scripts, theme)?.visit_calls(false, |f, args| {
        if let ("new", [dark, light]) = (f, args)
            && let (Some(dark), Some(light)) = (joined(dark), joined(light))
        {
            overrides = vec![dark, light];
        } else if let (true, [V::Path(base), V::Tab(t)]) = (f.ends_with("join"), args)
            && let Some(i) = THEMES
                .iter()
                .position(|n| base.ends_with(&format!("Themes.{n}Theme")))
        {
            found[i] = Some(t.clone());
        }
    });
    if let ([], [Some(dark), Some(light)]) = (&overrides[..], &found) {
        overrides = vec![dark.clone(), light.clone()];
    }
    ensure!(overrides.len() == 2, "no StudioTheme overrides in {theme}");
    // `getStudioColorClassTheme(theme)` maps StyleKeys to StudioColorClasses entries,
    // `{Dark, Light}` pairs, beneath the theme tables.
    let classes = module(scripts, &format!("{style}ColorSystem/StudioColorClasses"))?;
    let classes = field_table(&classes, "AlertBackground")?;
    let class_keys = module(
        scripts,
        &format!("{style}ColorSystem/getStudioColorClassTheme"),
    )?
    .tables()
    .into_iter()
    .max_by_key(|t| t.borrow().fields.len())
    .context("getStudioColorClassTheme table")?;
    let class = |path: &str, theme: &str| {
        let mut v = V::Tab(classes.clone());
        for part in path.split('.').chain([theme]) {
            let V::Tab(t) = v else { return None };
            v = t.borrow().get(part)?.clone();
        }
        Some(v)
    };
    let mut out = BTreeMap::new();
    for (theme, plugin) in THEMES.into_iter().zip(overrides) {
        let resolver = Resolver {
            theme,
            palettes: palettes.clone(),
            aliases: aliases.clone(),
            colors,
            shared,
        };
        // DeveloperStorybook ships these same tables as source. Reuse the
        // resolved colors, including Yellow[65] and the two Shift blends.
        if let Some([ramp, themed]) = swatches.as_deref_mut() {
            if ramp.is_empty() {
                for (name, value) in &system.borrow().fields {
                    if let V::Tab(t) = value {
                        let t = t.borrow();
                        let cards = (0..=t.items.len())
                            .filter_map(|i| {
                                Some((format!("{name}{i}"), resolver.hex(t.index(i as f64)?)?))
                            })
                            .collect();
                        ramp.push((name.to_string(), cards));
                    }
                }
            }
            themed.push((format!("{theme}Theme"), Vec::new()));
            for (name, value) in &classes.borrow().fields {
                if let V::Tab(t) = value {
                    let cards = t
                        .borrow()
                        .fields
                        .iter()
                        .filter_map(|(key, entry)| {
                            let pair = table(entry)?;
                            let color = resolver.hex(pair.borrow().get(theme)?)?;
                            Some((key.to_string(), color))
                        })
                        .collect();
                    themed.push((name.to_string(), cards));
                }
            }
        }
        let chunk = module(scripts, &format!("{style}Themes/{theme}Theme"))?;
        let table = chunk
            .tables()
            .into_iter()
            .max_by_key(|t| t.borrow().fields.len())
            .context("Framework theme table")?;
        let mut keys = BTreeMap::new();
        for (key, value) in &class_keys.borrow().fields {
            let path = match value {
                V::Path(p) => p.strip_suffix("[?]"),
                _ => None,
            };
            if let Some(color) = path
                .and_then(|p| class(p, theme))
                .and_then(|v| resolver.hex(&v))
            {
                let key = key.rsplit('.').next().unwrap_or_default();
                keys.insert(key.to_owned(), color);
            }
        }
        for (key, value) in table.borrow().fields.iter().chain(&plugin.borrow().fields) {
            if let Some(color) = resolver.hex(value) {
                keys.insert(key.to_string(), color);
            }
        }
        for key in [
            "MainBackground",
            "MainText",
            "ActionSelected",
            "ActionActivated",
            "InputFieldBackground",
        ] {
            ensure!(keys.contains_key(key), "Framework {theme} {key}");
        }
        out.insert(theme, keys);
    }
    Ok(out)
}

/// A plugin theme's nested style table, found by one of its sections, flattened to
/// `Section.Key` paths: numbers, strings, StyleKeys by name, and UDim, UDim2 and Vector2
/// constructors as their number arguments. `ComponentSymbols` keys become their names.
pub(super) fn style(
    scripts: &BTreeMap<String, Vec<u8>>,
    suffix: &str,
    section: &str,
) -> Result<BTreeMap<String, serde_json::Value>> {
    fn flatten(prefix: &str, v: &V, out: &mut BTreeMap<String, serde_json::Value>) {
        let value = match v {
            V::Num(n) => serde_json::json!(n),
            V::Str(s) => serde_json::json!(&**s),
            V::Path(p) => serde_json::json!(p.rsplit('.').next()),
            V::Call(f, args) if f.starts_with("UDim") || &**f == "Vector2.new" => {
                let Some(nums) = args
                    .iter()
                    .map(|a| match a {
                        V::Num(n) => Some(*n),
                        _ => None,
                    })
                    .collect::<Option<Vec<_>>>()
                else {
                    return;
                };
                serde_json::json!(nums)
            }
            V::Tab(t) => {
                for (key, v) in &t.borrow().fields {
                    let key = key.rsplit('.').next().unwrap_or_default();
                    let path = if prefix.is_empty() {
                        key.to_string()
                    } else {
                        format!("{prefix}.{key}")
                    };
                    flatten(&path, v, out);
                }
                return;
            }
            _ => return,
        };
        out.insert(prefix.to_owned(), value);
    }
    let root = module(scripts, suffix)?
        .tables()
        .into_iter()
        .find(|t| {
            t.borrow()
                .fields
                .iter()
                .any(|(key, v)| key.rsplit('.').next() == Some(section) && matches!(v, V::Tab(_)))
        })
        .with_context(|| format!("no {section} style in {suffix}"))?;
    let mut out = BTreeMap::new();
    flatten("", &V::Tab(root), &mut out);
    Ok(out)
}

pub(super) struct Framework {
    system: Option<rbx::Table>,
    colors: Option<rbx::Table>,
    classes: Option<rbx::Table>,
    /// StyleKey values and Foundation tokens, per theme.
    themes: Vec<(BTreeMap<String, V>, V)>,
}

pub(super) fn run(scripts: &BTreeMap<String, Vec<u8>>, suffix: &str) -> Result<V> {
    let chunk = module(scripts, suffix)?;
    let value = chunk.eval();
    Ok(chunk.closure(&value).unwrap_or(value))
}

fn lerp(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

impl Framework {
    pub(super) fn load(scripts: &BTreeMap<String, Vec<u8>>) -> Result<Self> {
        let style = "/DeveloperFramework/Style";
        let mut classes = BTreeMap::new();
        if let V::Tab(t) = run(
            scripts,
            &format!("{style}/ColorSystem/getStudioColorClassTheme"),
        )? {
            for (key, value) in &t.borrow().fields {
                classes.insert(key.to_string(), value.clone());
            }
        }
        let mut themes = Vec::new();
        for theme in THEMES {
            let mut keys = classes.clone();
            // DarkTheme returns join(classTheme, overrides): the overrides win.
            let overrides = module(scripts, &format!("{style}/Themes/{theme}Theme"))?
                .tables()
                .into_iter()
                .find(|t| t.borrow().get("MainBackground").is_some())
                .with_context(|| format!("{theme}Theme"))?;
            for (key, value) in &overrides.borrow().fields {
                keys.insert(key.to_string(), value.clone());
            }
            themes.push((
                keys,
                run(scripts, &format!("{style}/Themes/Foundation{theme}"))?,
            ));
        }
        Ok(Self {
            system: table(&run(scripts, &format!("{style}/ColorSystem"))?),
            colors: table(&run(scripts, &format!("{style}/Colors"))?),
            classes: table(&run(
                scripts,
                &format!("{style}/ColorSystem/StudioColorClasses"),
            )?),
            themes,
        })
    }

    fn walk(root: &V, path: &str) -> Option<V> {
        path.split('.')
            .try_fold(root.clone(), |v, key| table(&v)?.borrow().get(key).cloned())
    }

    fn number(&self, theme: usize, v: &V) -> Option<f64> {
        match v {
            V::Num(n) => Some(*n),
            V::Path(p) => self.number(theme, &Self::walk(&self.themes[theme].1, p)?),
            _ => None,
        }
    }

    /// `[r, g, b]` in 0..1.
    pub(super) fn rgb(&self, theme: usize, v: &V) -> Option<[f64; 3]> {
        self.color(theme, v, 0)
    }

    fn color(&self, theme: usize, v: &V, depth: u8) -> Option<[f64; 3]> {
        if depth > 16 {
            return None;
        }
        let next = |v: &V| self.color(theme, v, depth + 1);
        match v {
            V::Call(f, a) => match (&**f, &a[..]) {
                ("Color3.fromRGB", [V::Num(r), V::Num(g), V::Num(b)]) => {
                    Some([r / 255., g / 255., b / 255.])
                }
                ("Color3.new", [V::Num(r), V::Num(g), V::Num(b)]) => Some([*r, *g, *b]),
                ("Color3.fromHex", [V::Str(h)]) => {
                    let n = u32::from_str_radix(h.trim_start_matches('#'), 16).ok()?;
                    Some([16, 8, 0].map(|s| f64::from((n >> s) & 255) / 255.))
                }
                // Style/Colors: lighter and darker lerp toward white and black.
                ("lighter" | "darker", [c, V::Num(t)]) => {
                    let to = if &**f == "lighter" { 1. } else { 0. };
                    Some(lerp(next(c)?, [to; 3], *t))
                }
                (f, [c, other, t]) if f.ends_with(":Lerp") => {
                    Some(lerp(next(c)?, next(other)?, self.number(theme, t)?))
                }
                _ => None,
            },
            V::Tab(t) => next(t.borrow().get("Color3")?),
            V::Path(p) => {
                if let Some((name, index)) = p.strip_suffix(']').and_then(|p| p.split_once('[')) {
                    if index == "?" {
                        // getStudioColorClassTheme indexes each class by the theme name.
                        let class = Self::walk(&V::Tab(self.classes.clone()?), name)?;
                        return next(table(&class)?.borrow().get(THEMES[theme])?);
                    }
                    // ColorSystem builds its families from FoundationDark in either theme.
                    let family = self.system.as_ref()?.borrow().get(name).cloned()?;
                    let item = table(&family)?.borrow().index(index.parse().ok()?)?.clone();
                    return self.color(0, &item, depth + 1);
                }
                let (keys, foundation) = &self.themes[theme];
                let colors = |key: &str| self.colors.as_ref()?.borrow().get(key).cloned();
                // A plugin reaches these through `Framework.Style.StyleKey` and `.Colors`.
                if let Some((_, key)) = p.rsplit_once("StyleKey.") {
                    return next(keys.get(key)?);
                }
                if let Some((_, key)) = p.rsplit_once("Colors.") {
                    return next(&colors(key)?);
                }
                if let Some(v) = keys.get(&**p) {
                    return next(v);
                }
                if let Some(v) = colors(p) {
                    return next(&v);
                }
                next(&Self::walk(foundation, p)?)
            }
            _ => None,
        }
    }

    fn hex(&self, theme: usize, v: &V) -> Option<String> {
        let c = self
            .rgb(theme, v)?
            .map(|c| (c.clamp(0., 1.) * 255.).round() as u8);
        Some(hex(c[0], c[1], c[2], 255))
    }

    /// A style value: a color as `#RRGGBB`, a number, text (a StyleKey's own text such as an
    /// image path) or an enum item such as `Enum.Font.SourceSans`.
    fn value(&self, theme: usize, v: &V) -> Option<Value> {
        if let Some(color) = self.hex(theme, v) {
            return Some(color.into());
        }
        match v {
            V::Num(n) => Some((*n).into()),
            V::Bool(b) => Some((*b).into()),
            V::Str(s) => Some(s.to_string().into()),
            V::Path(p) if p.starts_with("Enum.") => Some(p.to_string().into()),
            V::Path(p) => {
                let key = p.rsplit_once("StyleKey.").map_or(&**p, |(_, k)| k);
                match self.themes[theme].0.get(key)? {
                    V::Path(_) => None,
                    v => self.value(theme, v),
                }
            }
            _ => None,
        }
    }

    /// A style table (MakeTheme, a component style) flattened to `a.b` keys, per theme. A
    /// joined style (`Dictionary.join(base, overrides)`) contributes its table argument.
    pub(super) fn flatten(
        &self,
        theme: usize,
        t: &Tab,
        prefix: &str,
        out: &mut BTreeMap<String, Value>,
    ) {
        for (key, value) in &t.fields {
            let name = format!("{prefix}{key}");
            if let Some(v) = self.value(theme, value) {
                // Zero and empty values read the same as absent ones, as `nil` does in
                // `UDim2.new`.
                if v.as_f64() != Some(0.) && v != "" {
                    out.insert(name, v);
                }
            } else if let Some(inner) = table(value) {
                self.flatten(theme, &inner.borrow(), &format!("{name}."), out);
            }
        }
    }
}
