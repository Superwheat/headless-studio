//! DeveloperFramework `Styling.createStyleSheet` (and `createStudioDesign`, which builds its
//! token sheets with it) stores every Color3 token through `Style/getClosestColorSystemColor`,
//! so a sheet paints palette colours rather than its literals.
//!
//! The lookup works in two steps:
//! - A cache, seeded from two sources:
//!   - every `ColorSystem_Deprecated` entry maps to the `ColorSystem` entry at its place;
//!   - the module's own hex keys map to the colours it gives them.
//! - Any other colour goes to the nearest `ColorSystem` colour by RGB distance, Turquoise
//!   excepted.
//!
//! `ColorSystem` holds the Extended colours of the RbxDesignFoundations that the package
//! links. Every value is read from the plugin's own DeveloperFramework copy.
use super::*;
use crate::rbx::Table;

pub(super) struct Palette {
    seeds: BTreeMap<String, [u8; 3]>,
    colors: Vec<[u8; 3]>,
    system: BTreeMap<String, BTreeMap<String, [u8; 3]>>,
}

fn rgb(v: &V) -> Option<[u8; 3]> {
    match v {
        V::Call(f, args) => match (&**f, &args[..]) {
            ("Color3.fromRGB", [V::Num(r), V::Num(g), V::Num(b)]) => {
                Some([*r as u8, *g as u8, *b as u8])
            }
            ("Color3.fromHex", [V::Str(s)]) => parse(s),
            _ => None,
        },
        _ => None,
    }
}

/// The cache key: `Color3:ToHex()`.
fn key([r, g, b]: [u8; 3]) -> String {
    format!("{r:02x}{g:02x}{b:02x}")
}

fn parse(hex: &str) -> Option<[u8; 3]> {
    let hex = hex.trim_start_matches('#');
    let [_, r, g, b] = u32::from_str_radix(hex.get(..6)?, 16).ok()?.to_be_bytes();
    Some([r, g, b])
}

/// A palette category's entries by key: `[0]` is a field, `[10]`.. the array part.
fn entries(t: &Table) -> Vec<(String, V)> {
    let t = t.borrow();
    let items = t.items.iter().enumerate();
    items
        .map(|(i, v)| ((i + 1).to_string(), v.clone()))
        .chain(t.fields.iter().map(|(k, v)| (k.to_string(), v.clone())))
        .filter(|(_, v)| !matches!(v, V::Nil))
        .collect()
}

fn categories(v: &V) -> BTreeMap<String, Table> {
    let V::Tab(t) = v else { return BTreeMap::new() };
    let t = t.borrow();
    let tables = t.fields.iter().filter_map(|(name, v)| match v {
        V::Tab(t) => Some((name.to_string(), t.clone())),
        _ => None,
    });
    tables.collect()
}

impl Palette {
    pub(super) fn load(scripts: &BTreeMap<String, Vec<u8>>) -> Result<Self> {
        let style = "DeveloperFramework/Style/";
        let link = module(scripts, "/_Index/DeveloperFramework/RbxDesignFoundations")?;
        let package = link
            .strings()
            .find(|s| s.starts_with("RbxDesignFoundations-"))
            .context("DeveloperFramework RbxDesignFoundations link")?;
        let tokens = framework::run(
            scripts,
            &format!("/{package}/RbxDesignFoundations/tokens/Dark"),
        )?;
        // ColorSystem entries read `Tokens.Dark(1).Color.Extended.<Hue>.<Hue>_<n>.Color3`.
        let token = |path: &str| {
            let mut v = tokens.clone();
            for key in path.split('.') {
                let V::Tab(t) = v else { return None };
                v = t.borrow().get(key)?.clone();
            }
            rgb(&v)
        };
        let system = module(scripts, &format!("{style}ColorSystem"))?
            .tables()
            .into_iter()
            .find(|t| t.borrow().get("Gray").is_some())
            .context("ColorSystem table")?;
        let system: BTreeMap<String, BTreeMap<String, [u8; 3]>> = categories(&V::Tab(system))
            .into_iter()
            .map(|(name, t)| {
                let resolve = |(key, v): (String, V)| match v {
                    V::Path(p) => Some((key, token(&p)?)),
                    _ => None,
                };
                (name, entries(&t).into_iter().filter_map(resolve).collect())
            })
            .collect();
        let at = |hue: &str, key: &str| system.get(hue)?.get(key).copied();
        let mut seeds = BTreeMap::new();
        let deprecated = module(
            scripts,
            &format!("{style}ColorSystem/ColorSystem_Deprecated"),
        )?;
        for (hue, t) in categories(&deprecated.eval()) {
            for (index, v) in entries(&t) {
                if let (Some(old), Some(new)) = (rgb(&v), at(&hue, &index)) {
                    seeds.insert(key(old), new);
                }
            }
        }
        // `cache["2e2e2e"] = { color = ColorSystem.Gray[110], .. }` and literal colours.
        for t in module(scripts, &format!("{style}getClosestColorSystemColor"))?.tables() {
            for (hex, v) in &t.borrow().fields {
                let V::Tab(entry) = v else { continue };
                let color = match entry.borrow().get("color") {
                    Some(V::Path(p)) => p
                        .strip_suffix(']')
                        .and_then(|p| p.split_once('['))
                        .and_then(|(hue, i)| at(hue, i)),
                    Some(v) => rgb(v),
                    None => None,
                };
                seeds.extend(color.map(|c| (hex.to_ascii_lowercase(), c)));
            }
        }
        let colors = system
            .iter()
            .filter(|(hue, _)| *hue != "Turquoise")
            .flat_map(|(_, t)| t.values().copied())
            .collect::<Vec<_>>();
        ensure!(!colors.is_empty() && !seeds.is_empty(), "empty ColorSystem");
        Ok(Self {
            seeds,
            colors,
            system,
        })
    }

    /// Ribbon's GeneralTokens mixes Color3 literals and ColorSystem.Gray[n] entries.
    pub(super) fn token(&self, v: &V) -> Option<String> {
        let color = match v {
            V::Path(p) => {
                let (hue, i) = p.strip_suffix(']')?.split_once('[')?;
                *self.system.get(hue.rsplit('.').next()?)?.get(i)?
            }
            _ => rgb(v)?,
        };
        self.snap(&key(color)).ok()
    }

    /// The `#RRGGBB` a style sheet stores for this Color3 literal.
    pub(super) fn snap(&self, color: &str) -> Result<String> {
        let c = parse(color).with_context(|| format!("not a colour: {color}"))?;
        let distance = |p: &[u8; 3]| {
            (0..3)
                .map(|i| (p[i] as i32 - c[i] as i32).pow(2))
                .sum::<i32>()
        };
        let [r, g, b] = match self.seeds.get(&key(c)) {
            Some(&seed) => seed,
            None => *self
                .colors
                .iter()
                .min_by_key(|&p| distance(p))
                .context("palette")?,
        };
        Ok(hex(r, g, b, 255))
    }
}
