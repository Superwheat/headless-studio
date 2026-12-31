//! DeveloperFramework as an audio editor loads it. Components with a `styles` module follow the
//! StudioDesign sheet (Styling/createStudioDesign): StudioMixins and the components' rules over
//! `<Theme>ThemeTokens`, StudioPalette and the rules' attributes. Components with only a `style`
//! table read the legacy theme, Style/Themes/<Theme>Theme joined over
//! getStudioColorClassTheme(<Theme>); those land under `@StyleKey` and `@<Component>`, nested
//! fields joined with dots. Colors resolve through ColorSystem palettes (Foundation `Tokens.Dark`
//! extended colors), Style/Colors aliases, `lighter`, `darker`, `Lerp` and Foundation
//! `blendColors`.
use super::super::*;
use super::value;
use serde_json::Value;

const ROOT: &str = "/_Index/DeveloperFramework/DeveloperFramework/";
/// Components the audio editors draw from their StudioDesign rules.
const DESIGN: [&str; 6] = [
    "Image",
    "Pane",
    "TextLabel",
    "SelectInput",
    "TextInput",
    "SimpleTab",
];
/// Components they draw from the legacy theme.
const LEGACY: [&str; 4] = [
    "DropdownMenu",
    "RoundBox",
    "RangeSlider",
    "DEPRECATED_Button",
];

type Rgb = [f64; 3];

pub(super) struct Framework {
    pub rules: Vec<V>,
    /// Theme tokens and rule attributes, then StudioPalette.
    pub tokens: Vec<rbx::Table>,
    pub legacy: BTreeMap<String, BTreeMap<String, Value>>,
}

struct Palette {
    tokens: V,
    system: V,
    system_tokens: V,
    aliases: V,
    classes: V,
}

fn walk(v: &V, path: &str) -> Option<V> {
    path.split('.').try_fold(v.clone(), |v, key| match v {
        V::Tab(t) => t.borrow().get(key).cloned(),
        _ => None,
    })
}

/// `Gray[80]`: ColorSystem keeps index 0 as a field and 10..120 in the array part.
fn index(v: &V, key: &str) -> Option<V> {
    let (name, n) = key.strip_suffix(']')?.split_once('[')?;
    let V::Tab(t) = walk(v, name)? else {
        return None;
    };
    let t = t.borrow();
    t.get(n).cloned().or_else(|| {
        t.items
            .get(n.parse::<usize>().ok()?.checked_sub(1)?)
            .cloned()
    })
}

fn lerp(a: Rgb, b: Rgb, t: f64) -> Rgb {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

fn color(c: Rgb) -> V {
    let n = c.map(|x| V::Num((x * 255.).round().clamp(0., 255.)));
    V::Call("Color3.fromRGB".into(), n.into())
}

impl Palette {
    fn rgb(&self, v: &V, tokens: &V) -> Option<Rgb> {
        match v {
            V::Path(p) => {
                if let Some(v) = walk(tokens, p) {
                    return self.rgb(&v, tokens);
                }
                if let Some(v) = index(&self.system, p) {
                    return self.rgb(&v, &self.system_tokens);
                }
                let v = walk(&self.classes, p).or_else(|| walk(&self.aliases, p))?;
                self.rgb(&v, tokens)
            }
            V::Call(f, a) => {
                let num = |i: usize| match a.get(i)? {
                    V::Num(n) => Some(*n),
                    V::Path(p) => match walk(tokens, p)? {
                        V::Num(n) => Some(n),
                        _ => None,
                    },
                    _ => None,
                };
                let rgb = |i: usize| self.rgb(a.get(i)?, tokens);
                // A Foundation token: its color and opacity.
                let layer = |i: usize| -> Option<(Rgb, f64)> {
                    let V::Path(p) = a.get(i)? else { return None };
                    let t = table(&walk(tokens, p)?)?;
                    let t = t.borrow();
                    let alpha = match t.get("Transparency") {
                        Some(V::Num(n)) => 1. - n,
                        _ => 1.,
                    };
                    Some((self.rgb(t.get("Color3")?, tokens)?, alpha))
                };
                match f.rsplit(['.', ':']).next()? {
                    "fromRGB" => Some([num(0)? / 255., num(1)? / 255., num(2)? / 255.]),
                    "new" if f.ends_with("Color3.new") => Some([num(0)?, num(1)?, num(2)?]),
                    "fromHex" => {
                        let V::Str(s) = a.first()? else { return None };
                        let n = u32::from_str_radix(s.trim_start_matches('#'), 16).ok()?;
                        Some([16, 8, 0].map(|s| f64::from((n >> s) & 255) / 255.))
                    }
                    "lighter" => Some(lerp(rgb(0)?, [1.; 3], num(1)?)),
                    "darker" => Some(lerp(rgb(0)?, [0.; 3], num(1)?)),
                    "Lerp" => Some(lerp(rgb(0)?, rgb(1)?, num(2)?)),
                    // Foundation Utility.blendColors: the second token over the first.
                    "blendColors" => {
                        let ((base, a0), (top, a1)) = (layer(0)?, layer(1)?);
                        let alpha = a1 + a0 * (1. - a1);
                        Some(std::array::from_fn(|i| {
                            (top[i] * a1 + base[i] * a0 * (1. - a1)) / alpha
                        }))
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// A token table with every color it can resolve made a plain `Color3.fromRGB`.
    fn resolve(&self, v: &V) -> Option<rbx::Table> {
        let fields = table(v)?
            .borrow()
            .fields
            .iter()
            .map(|(k, v)| {
                let v = match v {
                    V::Path(_) | V::Call(..) => self.rgb(v, &self.tokens).map_or(v.clone(), color),
                    v => v.clone(),
                };
                (k.clone(), v)
            })
            .collect();
        Some(std::rc::Rc::new(std::cell::RefCell::new(rbx::Tab {
            fields,
            ..Default::default()
        })))
    }
}

/// Nested style tables with dotted keys; `join(a, b)` keeps b's fields over a's.
fn flatten(v: &V, at: &str, keys: &BTreeMap<String, Value>, out: &mut BTreeMap<String, Value>) {
    let fields = match v {
        V::Tab(t) => t.borrow().fields.clone(),
        V::Call(_, a) => return a.iter().for_each(|v| flatten(v, at, keys, out)),
        _ => return,
    };
    for (k, v) in fields {
        let key = format!("{at}{k}");
        match &v {
            _ if k.starts_with('&') => {}
            V::Tab(_) => flatten(&v, &format!("{key}."), keys, out),
            V::Call(_, a) if a.iter().any(|v| matches!(v, V::Tab(_))) => {
                flatten(&v, &format!("{key}."), keys, out)
            }
            V::Path(p) if keys.contains_key(&**p) => {
                out.insert(key, keys[&**p].clone());
            }
            v => {
                if let Some(v) = value(&Sheets::default(), v) {
                    out.insert(key, v);
                }
            }
        }
    }
}

pub(super) fn load(scripts: &BTreeMap<String, Vec<u8>>, theme: &str) -> Result<Framework> {
    let get = |path: &str| module(scripts, &format!("{ROOT}{path}"));
    let eval = |path: &str| get(path).map(|m| m.eval());
    // Foundation token modules return `function(scale)`.
    let tokens = |m: rbx::Chunk| m.closure(&m.eval()).context("Foundation token function");
    // ColorSystem requires the RbxDesignFoundations its package links.
    let link = module(scripts, "/_Index/DeveloperFramework/RbxDesignFoundations").map_or(
        Ok(None),
        |m| {
            let a = args(&m.eval(), "require").context("RbxDesignFoundations link")?;
            let Some(V::Path(p)) = a.first() else {
                bail!("RbxDesignFoundations link path")
            };
            let folder = p
                .split_once("_Index.")
                .and_then(|(_, p)| p.rsplit_once('.'));
            Ok(folder.map(|(folder, name)| format!("/_Index/{folder}/{name}/tokens/Dark")))
        },
    )?;
    let palette = Palette {
        tokens: tokens(get(&format!("Style/Themes/Foundation{theme}"))?)?,
        system: eval("Style/ColorSystem")?,
        system_tokens: match link {
            Some(path) => tokens(module(scripts, &path)?)?,
            None => tokens(get("Style/Themes/FoundationDark")?)?,
        },
        aliases: eval("Style/Colors")?,
        classes: eval("Style/ColorSystem/StudioColorClasses")?,
    };

    let classes = get("Style/ColorSystem/getStudioColorClassTheme")?;
    let classes = classes
        .call(&classes.eval(), &[V::Str(theme.into())])
        .context("getStudioColorClassTheme")?;
    let own = get(&format!("Style/Themes/{theme}Theme"))?
        .tables()
        .into_iter()
        .max_by_key(|t| t.borrow().fields.len())
        .context("theme table")?;
    let mut keys = BTreeMap::new();
    for t in [table(&classes).context("class theme")?, own] {
        for (k, v) in &palette.resolve(&V::Tab(t)).unwrap().borrow().fields {
            if let Some(v) = value(&Sheets::default(), v) {
                keys.insert(k.to_string(), v);
            }
        }
    }
    let mut legacy = BTreeMap::new();
    for name in LEGACY {
        let mut out = BTreeMap::new();
        flatten(
            &eval(&format!("UI/Components/{name}/style"))?,
            "",
            &keys,
            &mut out,
        );
        legacy.insert(format!("@{name}"), out);
    }
    legacy.insert("@StyleKey".into(), keys);

    let mut rules = items(Some(&eval("Styling/StudioMixins")?));
    let mut sheet_tokens = vec![
        palette
            .resolve(&eval(&format!("Styling/{theme}ThemeTokens"))?)
            .context("theme tokens")?,
    ];
    for name in DESIGN {
        let rule = eval(&format!("UI/Components/{name}/styles"))?;
        // A rule's attributes are tokens for its properties.
        sheet_tokens.extend(args(&rule, "createStyleRule").and_then(|a| table(a.get(3)?)));
        rules.push(rule);
    }
    sheet_tokens.extend(palette.resolve(&eval("Styling/StudioPalette")?));
    Ok(Framework {
        rules,
        tokens: sheet_tokens,
        legacy,
    })
}
